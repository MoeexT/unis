//! Installed-application list, search, sorting, and details view.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::base::{Radio as BaseRadio, Tab, Tabs};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, FocusTrapElement as _, Icon, SelectionKey, Sizable as _,
    TITLE_BAR_HEIGHT, TitleBar, VirtualListScrollHandle,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    clipboard::Clipboard,
    color_picker::{ColorPickerEvent, ColorPickerState, ColorSelect},
    h_flex,
    input::{InputEvent, InputState},
    scroll::ScrollableElement as _,
    status_bar::StatusBar,
    table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use unis_app::{
    AppError, AppIcon, BrokenRefScanPhase, BrokenRefScanProgress, CleanupCancellation, CleanupMode,
    CleanupOutcome, CleanupPhase, CleanupProgress, HistoryRefresh, LeftoverPreviewSession,
    LeftoverScanPhase, LeftoverScanProgress, LeftoverSnapshotSession, RestorePlan, RestoreReport,
    RuntimeAnalysisProgress, WindowPickerCopy, describe_uninstall_command,
};
use unis_core::{
    AccentPreference, AccentPreset, AppCategory, AppFilter, AppLanguage, AppSortKey, AppSource,
    AppearanceSettings, BackupSummary, BasePalettePreference, BrokenRefCandidate, ColumnWidths,
    EffectiveMotion, EffectiveWindowMaterial, ExitOutcome, HistoryEntry, HistoryKind,
    INSTALL_DATE_COLUMN_MAX_WIDTH, INSTALL_DATE_COLUMN_MIN_WIDTH, InstallScope, InstalledApp,
    IrreversibleChange, JobState, LeftoverTarget, MaterialUnavailableReason, MotionPreference,
    NAME_COLUMN_MAX_WIDTH, NAME_COLUMN_MIN_WIDTH, OperationHistory, OwnerObservation, OwnerWindow,
    OwnershipLookup, PUBLISHER_COLUMN_MAX_WIDTH, PUBLISHER_COLUMN_MIN_WIDTH, Palette, RemovalState,
    ResolvedAppearance, SIZE_COLUMN_MAX_WIDTH, SIZE_COLUMN_MIN_WIDTH, SemanticCategory,
    SlimmingPlan, SortDirection, SortSpec, SurfacePattern, SystemAppearance, TargetOccupancy,
    ThemePreference, UiSettings, UninstallMode, UninstallPlan, UninstallReceipt, UninstallResult,
    VERSION_COLUMN_MAX_WIDTH, VERSION_COLUMN_MIN_WIDTH, VisibleColumns, WindowMaterialPreference,
    material_unavailable_reason, query_app_indices, registry_key_display_path,
};

use crate::actions::{AppActions, ScanActionError, SystemActions, UninstallProgress};
use crate::cleanup_page::{
    BrokenRefGroupMotion, BrokenRefListRow, CleanupSection, CleanupSectionMotion,
    RuntimeGroupMotion, RuntimeListRow, broken_kind_label,
};
use crate::components::{
    ActionTone, action_button, app_icon, disclosure_toggle, fact_line, flag_badge,
    indeterminate_progress_meter, loading_spinner, loading_state_view, notice_panel,
    notice_presentation, pane_heading, pill, progress_meter, search_input, state_icon, state_view,
};
use crate::context_menu::AppContextMenu;
use crate::format::{
    format_install_date, format_local_timestamp, format_size_bytes, format_size_kb,
};
use crate::group_list::{GroupCollapseMotion, GroupedList};
use crate::i18n::{Locale, Strings};
use crate::leftover::{LeftoverPreviewView, target_label};
use crate::row_motion::{self, RowFrame};
use crate::scroll_motion::{SmoothScroll, vertical_scrollbar_overlay};
use crate::settings_page::{SettingsCategory, SettingsCategoryMotion};
use crate::task::{
    CancelEffect, NoticeTone, ScanRetry, TaskBoard, TaskOutcome, TaskOutcomeAction, TaskStage,
};
use crate::theme::{self, metrics};

actions!(
    unis_inventory,
    [
        FocusSearch,
        OpenLocator,
        ShowShortcuts,
        CloseModal,
        UninstallSelected,
        NextPage,
        PreviousPage,
        ShowSoftware,
        ShowStoreApps,
        ShowSystemComponents,
        ShowUpdates,
        ShowHistory,
        ShowCleanup,
        ShowSettings
    ]
);

/// Background source for the installed-application snapshot.
pub trait InventorySource: Send + Sync + 'static {
    /// Read the installed applications; runs off the UI thread.
    fn load(&self) -> Result<Vec<InstalledApp>, String>;
}

/// Reads registry and MSI inventory through the application layer.
pub struct SystemInventorySource;

impl InventorySource for SystemInventorySource {
    fn load(&self) -> Result<Vec<InstalledApp>, String> {
        unis_app::list_installed().map_err(|error| error.to_string())
    }
}

/// Background source for decoded application icons.
pub trait IconSource: Send + Sync + 'static {
    /// Load icons for the snapshot; runs off the UI thread.
    fn load(&self, apps: Arc<[InstalledApp]>) -> Vec<AppIcon>;
}

/// Icon source used by tests and views that do not display icons.
pub struct NoopIconSource;

impl IconSource for NoopIconSource {
    fn load(&self, _apps: Arc<[InstalledApp]>) -> Vec<AppIcon> {
        Vec::new()
    }
}

/// Loads decoded icons from the Windows Shell with the on-disk cache.
pub struct SystemIconSource;

impl IconSource for SystemIconSource {
    fn load(&self, apps: Arc<[InstalledApp]>) -> Vec<AppIcon> {
        unis_app::load_app_icons(&apps)
    }
}

/// Background persistence for user-interface settings.
pub trait SettingsBackend: Send + Sync + 'static {
    fn load(&self) -> Result<UiSettings, String>;
    fn save(&self, settings: &UiSettings) -> Result<(), String>;
    fn reset(&self) -> Result<(), String>;
}

/// Persists settings in `%APPDATA%\unis\settings.json` through the app layer.
pub struct SystemSettingsBackend;

impl SettingsBackend for SystemSettingsBackend {
    fn load(&self) -> Result<UiSettings, String> {
        unis_app::load_ui_settings().map_err(|error| error.to_string())
    }

    fn save(&self, settings: &UiSettings) -> Result<(), String> {
        unis_app::save_ui_settings(settings).map_err(|error| error.to_string())
    }

    fn reset(&self) -> Result<(), String> {
        unis_app::reset_ui_settings().map_err(|error| error.to_string())
    }
}

/// Background persistence for the local operation timeline.
pub trait HistoryBackend: Send + Sync + 'static {
    /// Load the timeline and recheck operations that were waiting for a restart.
    fn load(&self) -> Result<HistoryRefresh, String>;
    /// Append one outcome and return the refreshed timeline.
    fn record(&self, kind: HistoryKind) -> Result<HistoryRefresh, String>;
}

/// Persists history in `%LOCALAPPDATA%\unis\history.json` through the app layer.
pub struct SystemHistoryBackend;

impl HistoryBackend for SystemHistoryBackend {
    fn load(&self) -> Result<HistoryRefresh, String> {
        unis_app::load_history_and_recheck().map_err(|error| error.to_string())
    }

    fn record(&self, kind: HistoryKind) -> Result<HistoryRefresh, String> {
        unis_app::record_history_and_refresh(kind).map_err(|error| error.to_string())
    }
}

/// Background source for current Windows appearance and capability state.
pub trait AppearanceSource: Send + Sync + 'static {
    fn snapshot(&self) -> SystemAppearance;
}

/// Reads Windows state through the application layer, never on the UI thread.
pub struct SystemAppearanceSource;

impl AppearanceSource for SystemAppearanceSource {
    fn snapshot(&self) -> SystemAppearance {
        unis_app::system_appearance()
    }
}

#[cfg(test)]
#[derive(Default)]
struct FixedAppearanceSource(SystemAppearance);

#[cfg(test)]
impl AppearanceSource for FixedAppearanceSource {
    fn snapshot(&self) -> SystemAppearance {
        self.0
    }
}

struct ViewBackends {
    settings: Arc<dyn SettingsBackend>,
    appearance: Arc<dyn AppearanceSource>,
    history: Arc<dyn HistoryBackend>,
}

#[cfg(test)]
struct NoopSettingsBackend;

#[cfg(test)]
impl SettingsBackend for NoopSettingsBackend {
    fn load(&self) -> Result<UiSettings, String> {
        Ok(UiSettings::default())
    }

    fn save(&self, _settings: &UiSettings) -> Result<(), String> {
        Ok(())
    }

    fn reset(&self) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
struct NoopHistoryBackend;

#[cfg(test)]
impl HistoryBackend for NoopHistoryBackend {
    fn load(&self) -> Result<HistoryRefresh, String> {
        Ok(HistoryRefresh {
            history: OperationHistory::default(),
            utc_offset_seconds: 0,
            rechecked: 0,
        })
    }

    fn record(&self, kind: HistoryKind) -> Result<HistoryRefresh, String> {
        let mut history = OperationHistory::default();
        history.push(0, kind);
        Ok(HistoryRefresh {
            history,
            utc_offset_seconds: 0,
            rechecked: 0,
        })
    }
}

/// Main window content: toolbar, virtualized list, details, and status bar.
pub struct InventoryView {
    pub(crate) locale: Locale,
    default_locale: Locale,
    pub(crate) settings: UiSettings,
    settings_backend: Arc<dyn SettingsBackend>,
    settings_revision: u64,
    settings_loaded: bool,
    persist_window_bounds: bool,
    user_navigated: bool,
    pub(crate) settings_error: Option<SettingsError>,
    pub(crate) settings_category: SettingsCategory,
    pub(crate) settings_search: Entity<InputState>,
    pub(crate) portable_root_input: Entity<InputState>,
    pub(crate) portable_root_error: Option<String>,
    pub(crate) update_route_input: Entity<InputState>,
    pub(crate) update_route_error: Option<String>,
    pub(crate) update_proxy_input: Entity<InputState>,
    pub(crate) update_proxy_error: Option<String>,
    pub(crate) settings_motion: Option<SettingsCategoryMotion>,
    pub(crate) about_whats_new_open: bool,
    pub(crate) about_licenses_open: bool,
    pub(crate) diagnostic_preview: Option<unis_app::DiagnosticReport>,
    pub(crate) checking_updates: bool,
    pub(crate) update_status: Option<Result<unis_core::UpdateCheckResult, String>>,
    pub(crate) sweep_report: Option<Rc<unis_core::BrokenRefSweepReport>>,
    pub(crate) sweep_report_options: Option<(bool, bool)>,
    pub(crate) broken_ref_selection: BTreeSet<String>,
    pub(crate) broken_ref_collapsed_groups: HashSet<&'static str>,
    pub(crate) broken_ref_group_motion: Option<BrokenRefGroupMotion>,
    pub(crate) broken_ref_skipped_open: bool,
    pub(crate) broken_ref_skipped_motion: Option<GroupCollapseMotion>,
    pub(crate) runtime_advisories: Option<Rc<Vec<unis_core::RuntimeAdvisory>>>,
    pub(crate) runtime_collapsed_groups: HashSet<&'static str>,
    pub(crate) runtime_group_motion: Option<RuntimeGroupMotion>,
    pub(crate) cleanup_section: CleanupSection,
    pub(crate) cleanup_motion: Option<CleanupSectionMotion>,
    pub(crate) cleanup_leftover_review: Option<CleanupLeftoverReview>,
    pub(crate) cleanup_leftover_origin_inline: bool,
    pub(crate) cleanup_exact_scan_open: bool,
    pub(crate) cleanup_broken_scroll: VirtualListScrollHandle,
    pub(crate) cleanup_broken_skipped_scroll: VirtualListScrollHandle,
    pub(crate) cleanup_runtime_scroll: VirtualListScrollHandle,
    pub(crate) cleanup_broken_list: GroupedList<BrokenRefListRow>,
    pub(crate) cleanup_broken_skipped_row_sizes: Rc<Vec<Size<Pixels>>>,
    pub(crate) cleanup_runtime_list: GroupedList<RuntimeListRow>,
    pub(crate) scan_target_input: Entity<InputState>,
    pub(crate) scan_target_error: Option<String>,
    pub(crate) history: HistoryState,
    history_backend: Arc<dyn HistoryBackend>,
    history_generation: u64,
    history_scroll: ScrollHandle,
    restore_origin: RestoreOrigin,
    owner_windows: Option<Result<Vec<OwnerWindow>, String>>,
    owner_windows_generation: u64,
    ownership_generation: u64,
    system_appearance: SystemAppearance,
    pub(crate) resolved_appearance: ResolvedAppearance,
    appearance_source: Arc<dyn AppearanceSource>,
    base_picker: Entity<ColorPickerState>,
    accent_picker: Entity<ColorPickerState>,
    source: Arc<dyn InventorySource>,
    icon_source: Arc<dyn IconSource>,
    pub(crate) actions: Arc<dyn AppActions>,
    search: Entity<InputState>,
    table: Entity<TableState<AppTable>>,
    column_resize: Option<LiveColumnResize>,
    pub(crate) snapshot: Option<Arc<[InstalledApp]>>,
    icons: Arc<BTreeMap<String, Arc<RenderImage>>>,
    pub(crate) page: InventoryPage,
    page_selection: HashMap<InventoryPage, String>,
    page_motion: Option<PageMotion>,
    navigation_history: Vec<InventoryLocation>,
    navigation_index: usize,
    pub(crate) filter: AppFilter,
    pub(crate) selected_id: Option<String>,
    pub(crate) context_menu: Option<AppContextMenu>,
    pub(crate) enrichment_cache: HashMap<String, unis_core::AppEnrichment>,
    pub(crate) enrichment_in_flight: Option<String>,
    pub(crate) reappeared_apps: Vec<unis_core::ReappearedApp>,
    pub(crate) install_cohorts: BTreeMap<String, unis_core::InstallCohortHint>,
    pub(crate) batch_queue: Vec<InstalledApp>,
    loading: bool,
    error: Option<String>,
    generation: u64,
    icon_generation: u64,
    backups: BackupListState,
    backup_generation: u64,
    leftover_cache: LeftoverScanCache,
    uninstall_receipt: Option<UninstallReceipt>,
    pub(crate) tasks: TaskBoard,
    detached_review: Option<DetachedReview>,
    pub(crate) modal: Option<Modal>,
    modal_motion: Option<ModalMotion>,
    modal_scroll: ScrollHandle,
    pub(crate) details_scroll: ScrollHandle,
    details_motion: Option<DetailsPaneMotion>,
    pub(crate) settings_scroll: ScrollHandle,
    #[cfg(test)]
    capture_viewport: Option<Size<Pixels>>,
    table_exits: Vec<TableRowExit>,
    page_focus: FocusHandle,
    pub(crate) modal_focus: FocusHandle,
    pub(crate) task_focus: FocusHandle,
    task_details_generation: u64,
    _load_task: Option<Task<()>>,
    _icon_task: Option<Task<()>>,
    pub(crate) _enrichment_task: Option<Task<()>>,
    pub(crate) _flow_task: Option<Task<()>>,
    _backup_task: Option<Task<()>>,
    _settings_load_task: Option<Task<()>>,
    _settings_save_task: Option<Task<()>>,
    _appearance_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub(crate) enum InventoryPage {
    #[default]
    Software,
    StoreApps,
    SystemComponents,
    Updates,
    History,
    Cleanup,
    Settings,
}

impl InventoryPage {
    const ALL: [Self; 7] = [
        Self::Software,
        Self::StoreApps,
        Self::SystemComponents,
        Self::Updates,
        Self::History,
        Self::Cleanup,
        Self::Settings,
    ];

    fn category(self) -> Option<AppCategory> {
        match self {
            Self::Software => Some(AppCategory::Software),
            Self::StoreApps => Some(AppCategory::StoreApps),
            Self::SystemComponents => Some(AppCategory::SystemComponents),
            Self::Updates => Some(AppCategory::Updates),
            Self::History | Self::Cleanup | Self::Settings => None,
        }
    }

    fn from_startup(page: unis_core::StartupPage) -> Self {
        match page {
            unis_core::StartupPage::Software => Self::Software,
            unis_core::StartupPage::StoreApps => Self::StoreApps,
            unis_core::StartupPage::SystemComponents => Self::SystemComponents,
            unis_core::StartupPage::Updates => Self::Updates,
            unis_core::StartupPage::History => Self::History,
        }
    }

    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|page| *page == self)
            .unwrap_or_default()
    }

    fn step(self, backwards: bool) -> Self {
        let index = self.index();
        let next = if backwards {
            (index + Self::ALL.len() - 1) % Self::ALL.len()
        } else {
            (index + 1) % Self::ALL.len()
        };
        Self::ALL[next]
    }
}

#[derive(Clone, Copy)]
struct PageMotion {
    started_at: Instant,
    direction: f32,
}

#[derive(Clone, Copy)]
struct DetailsPaneMotion {
    started_at: Instant,
    from_width: f32,
    to_width: f32,
    opening: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsErrorKind {
    Load,
    Save,
    Reset,
}

#[derive(Debug, Clone)]
pub(crate) struct SettingsError {
    pub(crate) kind: SettingsErrorKind,
    pub(crate) detail: String,
}

enum SettingsWrite {
    Save(Box<UiSettings>),
    Reset,
}

#[derive(Clone)]
pub(crate) enum CleanupState {
    Idle,
    Failed(String),
    RescanFailed(String),
    RefreshFailed(String),
    ScanCancelled(LeftoverScanPhase),
    Cancelled(CleanupCancellation),
}

#[derive(Default)]
struct LeftoverScanCache {
    global: Option<LeftoverPreviewSession>,
    targets: BTreeMap<String, LeftoverPreviewSession>,
}

/// One divider drag, from the widths before the press to the live paired
/// layout. The table component changes one column per pointer move; the view
/// pairs that movement with the neighbor on the right until the drag ends.
#[derive(Clone, Copy)]
struct LiveColumnResize {
    index: usize,
    baseline_display: ColumnWidths,
    baseline_preferred: ColumnWidths,
    last_display: ColumnWidths,
}

const MAX_CACHED_TARGET_SCANS: usize = 32;
const STALE_DETACHED_REVIEW_AGE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReviewFreshness {
    Fresh,
    CachedOrStale,
}

#[derive(Default)]
struct BackupListState {
    loading: bool,
    items: Option<Vec<BackupSummary>>,
    error: Option<String>,
}

#[derive(Default)]
pub(crate) struct HistoryState {
    pub(crate) loading: bool,
    pub(crate) loaded: bool,
    pub(crate) history: OperationHistory,
    pub(crate) utc_offset_seconds: i64,
    pub(crate) error: Option<String>,
    pub(crate) save_error: Option<String>,
}

#[derive(Clone)]
pub(crate) enum LeftoverRescan {
    AfterUninstall {
        app: Arc<InstalledApp>,
        baseline: Option<Arc<LeftoverSnapshotSession>>,
    },
    Target(String),
    Observation(Box<OwnerObservation>),
    Global,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum RestoreOrigin {
    #[default]
    Backups,
    History,
}

fn leftover_target_key(target: &str) -> String {
    target.trim().to_lowercase()
}

#[derive(Clone)]
struct DetachedReview {
    view: Entity<LeftoverPreviewView>,
    app_name: String,
    reboot_required: bool,
    rescan: LeftoverRescan,
    freshness: ReviewFreshness,
    detached_at: Instant,
    cleanup: CleanupState,
}

#[derive(Clone)]
pub(crate) struct CleanupLeftoverReview {
    pub(crate) view: Entity<LeftoverPreviewView>,
    pub(crate) app_name: String,
    pub(crate) reboot_required: bool,
    pub(crate) rescan: LeftoverRescan,
    pub(crate) freshness: ReviewFreshness,
    pub(crate) cleanup: CleanupState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InventoryLocation {
    Page(InventoryPage),
    Settings(SettingsCategory),
    Cleanup(CleanupSection),
}

impl LeftoverRescan {
    fn same_target(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Global, Self::Global) => true,
            (Self::Target(left), Self::Target(right)) => {
                leftover_target_key(left) == leftover_target_key(right)
            }
            (Self::Observation(left), Self::Observation(right)) => left == right,
            (Self::AfterUninstall { app: left, .. }, Self::AfterUninstall { app: right, .. }) => {
                left.id == right.id
            }
            _ => false,
        }
    }
}

fn scan_for_rescan(
    actions: Arc<dyn AppActions>,
    rescan: &LeftoverRescan,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(LeftoverScanProgress),
) -> Result<LeftoverPreviewSession, ScanActionError> {
    match rescan {
        LeftoverRescan::AfterUninstall { app, baseline } => {
            actions.scan_leftovers(app, baseline.as_deref(), cancel, progress)
        }
        LeftoverRescan::Target(target) => {
            actions.scan_uninstalled_leftovers(target, cancel, progress)
        }
        LeftoverRescan::Observation(observation) => {
            actions.scan_associated_leftovers(observation, cancel, progress)
        }
        LeftoverRescan::Global => actions.scan_global_leftovers(cancel, progress),
    }
}

pub(crate) enum Modal {
    OwnershipLookup {
        input: Entity<InputState>,
        window_filter: Entity<InputState>,
        error: Option<String>,
        busy: bool,
    },
    OwnershipResult {
        lookup: Box<OwnershipLookup>,
        notice: Option<String>,
        reveal_error: Option<String>,
    },
    UninstallConfirm {
        app: Box<InstalledApp>,
        mode: UninstallMode,
        plan: Result<UninstallPlan, String>,
    },
    Busy {
        title: String,
        message: String,
    },
    Notice {
        tone: NoticeTone,
        title: String,
        body: String,
        show_backups: bool,
    },
    Leftovers {
        view: Entity<LeftoverPreviewView>,
        app_name: String,
        reboot_required: bool,
        rescan: LeftoverRescan,
        freshness: ReviewFreshness,
        cleanup: CleanupState,
    },
    CleanupConfirm {
        view: Entity<LeftoverPreviewView>,
        app_name: String,
        reboot_required: bool,
        rescan: LeftoverRescan,
        freshness: ReviewFreshness,
        mode: CleanupMode,
    },
    SlimConfirm {
        app_name: String,
        plan: Box<SlimmingPlan>,
        mode: CleanupMode,
    },
    BrokenRefCleanupConfirm {
        candidates: Vec<BrokenRefCandidate>,
        backup: bool,
    },
    Backups {
        error: Option<String>,
    },
    RestoreConfirm {
        plan: RestorePlan,
        overwrite: bool,
        selected: Vec<bool>,
        origin: RestoreOrigin,
    },
    DeleteBackupConfirm {
        backup: BackupSummary,
    },
    SelfUninstallConfirm {
        installed: bool,
    },
    Shortcuts,
    AppxRemoveConfirm {
        app: Box<InstalledApp>,
        full_name: String,
        is_system: bool,
    },
    ForceRemovalConfirm {
        app: Box<InstalledApp>,
        plan: Box<unis_core::ForceRemovalPlan>,
    },
    PermissionDenied {
        recovery: unis_core::PermissionDeniedRecovery,
    },
}

fn modal_motion_key(modal: &Modal) -> &'static str {
    match modal {
        Modal::OwnershipLookup { .. } => "ownership-lookup",
        Modal::OwnershipResult { .. } => "ownership-result",
        Modal::UninstallConfirm { .. } => "uninstall-confirm",
        Modal::Busy { .. } => "busy",
        Modal::Notice { .. } => "notice",
        Modal::Leftovers { .. } => "leftovers",
        Modal::CleanupConfirm { .. } => "cleanup-confirm",
        Modal::SlimConfirm { .. } => "slim-confirm",
        Modal::BrokenRefCleanupConfirm { .. } => "broken-ref-cleanup-confirm",
        Modal::Backups { .. } => "backups",
        Modal::RestoreConfirm { .. } => "restore-confirm",
        Modal::DeleteBackupConfirm { .. } => "delete-backup-confirm",
        Modal::SelfUninstallConfirm { .. } => "self-uninstall-confirm",
        Modal::Shortcuts => "shortcuts",
        Modal::AppxRemoveConfirm { .. } => "appx-remove-confirm",
        Modal::ForceRemovalConfirm { .. } => "force-removal-confirm",
        Modal::PermissionDenied { .. } => "permission-denied",
    }
}

enum OwnerQuery {
    Path(String),
    Window(OwnerWindow),
}

#[derive(Clone, Copy)]
struct ModalMotion {
    kind: &'static str,
    opened_at: Instant,
    replaced_at: Option<Instant>,
    content_fade: Duration,
    spec: theme::MotionSpec,
}

#[derive(Clone)]
struct TableRowExit {
    app: InstalledApp,
    selected: bool,
    top: Pixels,
    scroll_offset: Pixels,
    removed_at: Instant,
}

enum UninstallFlowEvent {
    Progress(UninstallProgress),
    Finished {
        baseline: Box<Option<LeftoverSnapshotSession>>,
        result: Result<UninstallResult, String>,
        receipt: Box<Option<UninstallReceipt>>,
    },
}

enum CleanupFlowEvent {
    Progress(CleanupProgress),
    Finished(Result<CleanupOutcome, String>),
}

enum ScanFlowEvent {
    Progress(LeftoverScanProgress),
    Finished(Result<LeftoverPreviewSession, ScanActionError>),
}

impl InventoryView {
    /// Create the production view backed by the real system inventory.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(
            window,
            cx,
            Arc::new(SystemInventorySource),
            Arc::new(SystemIconSource),
            Arc::new(SystemActions),
            Locale::preferred(),
            ViewBackends {
                settings: Arc::new(SystemSettingsBackend),
                appearance: Arc::new(SystemAppearanceSource),
                history: Arc::new(SystemHistoryBackend),
            },
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_sources(
        window: &mut Window,
        cx: &mut Context<Self>,
        source: Arc<dyn InventorySource>,
        icon_source: Arc<dyn IconSource>,
        locale: Locale,
    ) -> Self {
        Self::new_with_actions(
            window,
            cx,
            source,
            icon_source,
            Arc::new(SystemActions),
            locale,
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_actions(
        window: &mut Window,
        cx: &mut Context<Self>,
        source: Arc<dyn InventorySource>,
        icon_source: Arc<dyn IconSource>,
        actions: Arc<dyn AppActions>,
        locale: Locale,
    ) -> Self {
        Self::build(
            window,
            cx,
            source,
            icon_source,
            actions,
            locale,
            ViewBackends {
                settings: Arc::new(NoopSettingsBackend),
                appearance: Arc::new(FixedAppearanceSource::default()),
                history: Arc::new(NoopHistoryBackend),
            },
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_settings(
        window: &mut Window,
        cx: &mut Context<Self>,
        source: Arc<dyn InventorySource>,
        icon_source: Arc<dyn IconSource>,
        actions: Arc<dyn AppActions>,
        locale: Locale,
        settings_backend: Arc<dyn SettingsBackend>,
    ) -> Self {
        Self::build(
            window,
            cx,
            source,
            icon_source,
            actions,
            locale,
            ViewBackends {
                settings: settings_backend,
                appearance: Arc::new(FixedAppearanceSource::default()),
                history: Arc::new(NoopHistoryBackend),
            },
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_settings_and_appearance(
        window: &mut Window,
        cx: &mut Context<Self>,
        source: Arc<dyn InventorySource>,
        icon_source: Arc<dyn IconSource>,
        actions: Arc<dyn AppActions>,
        locale: Locale,
        settings_backend: Arc<dyn SettingsBackend>,
        appearance_source: Arc<dyn AppearanceSource>,
    ) -> Self {
        Self::build(
            window,
            cx,
            source,
            icon_source,
            actions,
            locale,
            ViewBackends {
                settings: settings_backend,
                appearance: appearance_source,
                history: Arc::new(NoopHistoryBackend),
            },
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_history(
        window: &mut Window,
        cx: &mut Context<Self>,
        source: Arc<dyn InventorySource>,
        icon_source: Arc<dyn IconSource>,
        actions: Arc<dyn AppActions>,
        locale: Locale,
        history_backend: Arc<dyn HistoryBackend>,
    ) -> Self {
        Self::build(
            window,
            cx,
            source,
            icon_source,
            actions,
            locale,
            ViewBackends {
                settings: Arc::new(NoopSettingsBackend),
                appearance: Arc::new(FixedAppearanceSource::default()),
                history: history_backend,
            },
        )
    }

    fn build(
        window: &mut Window,
        cx: &mut Context<Self>,
        source: Arc<dyn InventorySource>,
        icon_source: Arc<dyn IconSource>,
        actions: Arc<dyn AppActions>,
        locale: Locale,
        backends: ViewBackends,
    ) -> Self {
        let ViewBackends {
            settings: settings_backend,
            appearance: appearance_source,
            history: history_backend,
        } = backends;
        let default_locale = locale;
        let settings = UiSettings::default();
        let strings = locale.strings();
        let search = cx
            .new(|cx| InputState::new(window, cx).placeholder(strings.search_placeholder.clone()));
        let settings_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(strings.settings_search_placeholder.clone())
        });
        let portable_root_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(strings.settings_portable_placeholder.clone())
        });
        let update_route_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(strings.settings_update_route_placeholder.clone())
        });
        let update_proxy_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(strings.settings_update_network_proxy_placeholder.clone())
        });
        let scan_target_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(strings.scan_target_placeholder.clone())
        });
        let table = cx.new(|cx| {
            let mut delegate = AppTable::new(locale);
            delegate.set_column_widths(settings.column_widths);
            TableState::new(delegate, window, cx)
                .sortable(false)
                .col_movable(false)
                .col_resizable(true)
        });
        let modal_focus = cx.focus_handle();
        let task_focus = cx.focus_handle();
        let page_focus = cx.focus_handle();
        let initial_system = SystemAppearance::default();
        let initial_appearance = settings.appearance().resolve(&initial_system);
        let base_picker = cx.new(|cx| {
            ColorPickerState::new(window, cx)
                .default_value(theme::color(settings.base_palette.seed().rgb()))
        });
        let accent_picker = cx.new(|cx| {
            ColorPickerState::new(window, cx).default_value(theme::color(
                settings.accent.seed(initial_system.accent).rgb(),
            ))
        });
        let base_picker_subscription = cx.subscribe_in(
            &base_picker,
            window,
            |this: &mut Self, _picker, event: &ColorPickerEvent, window, cx| {
                if let ColorPickerEvent::Change(Some(value)) = event {
                    this.set_base_palette_preference(
                        BasePalettePreference::Custom(theme::color_hex(*value)),
                        window,
                        cx,
                    );
                }
            },
        );
        let accent_picker_subscription = cx.subscribe_in(
            &accent_picker,
            window,
            |this: &mut Self, _picker, event: &ColorPickerEvent, window, cx| {
                if let ColorPickerEvent::Change(Some(value)) = event {
                    this.set_accent_preference(
                        AccentPreference::Custom(theme::color_hex(*value)),
                        window,
                        cx,
                    );
                }
            },
        );

        let settings_search_subscription = cx.subscribe_in(
            &settings_search,
            window,
            |this: &mut Self, _input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.settings_scroll.set_offset(point(px(0.), px(0.)));
                    cx.notify();
                }
            },
        );
        let scan_target_subscription = cx.subscribe_in(
            &scan_target_input,
            window,
            |this: &mut Self, input, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.submit_cleanup_target_scan(window, cx),
                InputEvent::Change
                    if this.scan_target_error.is_some()
                        && !input.read(cx).value().trim().is_empty() =>
                {
                    this.scan_target_error = None;
                    cx.notify();
                }
                _ => {}
            },
        );
        let search_subscription = cx.subscribe_in(
            &search,
            window,
            |this: &mut Self, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.filter.query = input.read(cx).value().to_string();
                    this.rebuild_rows(cx);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.table.update(cx, |table, cx| {
                        table.focus_handle(cx).focus(window, cx);
                    });
                }
                _ => {}
            },
        );
        let table_subscription = cx.subscribe_in(
            &table,
            window,
            |this: &mut Self, table, event: &TableEvent, _window, cx| match event {
                TableEvent::SelectRow(row)
                | TableEvent::SelectCell(row, _)
                | TableEvent::DoubleClickedRow(row)
                | TableEvent::DoubleClickedCell(row, _) => {
                    let selected = table
                        .read(cx)
                        .delegate()
                        .app_id_at(*row)
                        .map(str::to_string);
                    this.set_selected_id(selected);
                    this.sync_delegate_selection(cx);
                    cx.notify();
                }
                TableEvent::ClearSelection => {
                    this.set_selected_id(None);
                    this.sync_delegate_selection(cx);
                    cx.notify();
                }
                TableEvent::ColumnWidthsChanged(widths) => {
                    this.apply_column_widths(widths, cx);
                }
                _ => {}
            },
        );
        let table_resize_observation = cx.observe(
            &table,
            |this: &mut Self, table: Entity<TableState<AppTable>>, cx: &mut Context<Self>| {
                if let Some((app, position)) = table.update(cx, |table, _| {
                    table.delegate_mut().pending_context_menu.take()
                }) {
                    this.open_app_context_menu(app, position, cx);
                }
                this.reconcile_live_column_resize(&table, cx);
            },
        );
        let bounds_subscription = cx.observe_window_bounds(window, |this, window, cx| {
            this.update_column_fit(window, cx);
            this.record_window_placement(window, cx);
        });

        let mut view = Self {
            locale,
            default_locale,
            settings,
            settings_backend,
            settings_revision: 0,
            settings_loaded: false,
            persist_window_bounds: !cfg!(test),
            user_navigated: false,
            settings_error: None,
            settings_category: SettingsCategory::default(),
            settings_search,
            portable_root_input,
            portable_root_error: None,
            update_route_input,
            update_route_error: None,
            update_proxy_input,
            update_proxy_error: None,
            settings_motion: None,
            about_whats_new_open: false,
            about_licenses_open: false,
            diagnostic_preview: None,
            checking_updates: false,
            update_status: None,
            sweep_report: None,
            sweep_report_options: None,
            broken_ref_selection: BTreeSet::new(),
            broken_ref_collapsed_groups: HashSet::new(),
            broken_ref_group_motion: None,
            broken_ref_skipped_open: false,
            broken_ref_skipped_motion: None,
            runtime_advisories: None,
            runtime_collapsed_groups: HashSet::new(),
            runtime_group_motion: None,
            cleanup_section: CleanupSection::default(),
            cleanup_motion: None,
            cleanup_leftover_review: None,
            cleanup_leftover_origin_inline: false,
            cleanup_exact_scan_open: false,
            cleanup_broken_scroll: VirtualListScrollHandle::new(),
            cleanup_broken_skipped_scroll: VirtualListScrollHandle::new(),
            cleanup_runtime_scroll: VirtualListScrollHandle::new(),
            cleanup_broken_list: GroupedList::default(),
            cleanup_broken_skipped_row_sizes: Rc::new(Vec::new()),
            cleanup_runtime_list: GroupedList::default(),
            scan_target_input,
            scan_target_error: None,
            history: HistoryState::default(),
            history_backend,
            history_generation: 0,
            history_scroll: ScrollHandle::new(),
            restore_origin: RestoreOrigin::Backups,
            owner_windows: None,
            owner_windows_generation: 0,
            ownership_generation: 0,
            system_appearance: initial_system,
            resolved_appearance: initial_appearance,
            appearance_source,
            base_picker,
            accent_picker,
            source,
            icon_source,
            actions,
            search,
            table,
            column_resize: None,
            snapshot: None,
            icons: Arc::new(BTreeMap::new()),
            page: InventoryPage::Software,
            page_selection: HashMap::new(),
            page_motion: None,
            navigation_history: vec![InventoryLocation::Page(InventoryPage::Software)],
            navigation_index: 0,
            filter: AppFilter::new(),
            selected_id: None,
            context_menu: None,
            enrichment_cache: HashMap::new(),
            enrichment_in_flight: None,
            reappeared_apps: Vec::new(),
            install_cohorts: BTreeMap::new(),
            batch_queue: Vec::new(),
            loading: false,
            error: None,
            generation: 0,
            icon_generation: 0,
            backups: BackupListState::default(),
            backup_generation: 0,
            leftover_cache: LeftoverScanCache::default(),
            uninstall_receipt: None,
            tasks: TaskBoard::default(),
            detached_review: None,
            modal: None,
            modal_motion: None,
            modal_scroll: ScrollHandle::new(),
            details_scroll: ScrollHandle::new(),
            details_motion: None,
            settings_scroll: ScrollHandle::new(),
            #[cfg(test)]
            capture_viewport: None,
            table_exits: Vec::new(),
            page_focus,
            modal_focus,
            task_focus,
            task_details_generation: 0,
            _load_task: None,
            _icon_task: None,
            _enrichment_task: None,
            _flow_task: None,
            _backup_task: None,
            _settings_load_task: None,
            _settings_save_task: None,
            _appearance_task: None,
            _subscriptions: vec![
                search_subscription,
                settings_search_subscription,
                scan_target_subscription,
                table_subscription,
                table_resize_observation,
                base_picker_subscription,
                accent_picker_subscription,
                bounds_subscription,
            ],
        };
        view.update_column_fit(window, cx);
        view.apply_resolved_appearance(window, cx);
        view.start_appearance_watch(window, cx);
        view.load_settings(window, cx);
        view.reload(cx);
        view.refresh_backups(cx);
        view.refresh_history(cx);
        view.search.update(cx, |input, cx| {
            input.focus(window, cx);
        });
        view
    }

    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.loading = true;
        self.error = None;
        let source = self.source.clone();
        let task = cx.background_executor().spawn(async move { source.load() });
        self._load_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.loading = false;
                match result {
                    Ok(apps) => {
                        view.error = None;
                        view.apply_snapshot(Arc::from(apps.into_boxed_slice()), cx);
                    }
                    Err(error) => {
                        view.error = Some(error);
                        cx.notify();
                    }
                }
            });
        }));
        cx.notify();
    }

    fn refresh_backups(&mut self, cx: &mut Context<Self>) {
        self.backup_generation = self.backup_generation.wrapping_add(1);
        let generation = self.backup_generation;
        self.backups.loading = true;
        self.backups.error = None;
        let actions = self.actions.clone();
        let task = cx
            .background_executor()
            .spawn(async move { actions.list_backups() });
        self._backup_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                if view.backup_generation != generation {
                    return;
                }
                view.backups.loading = false;
                match result {
                    Ok(items) => {
                        view.backups.items = Some(items);
                        view.backups.error = None;
                    }
                    Err(error) => {
                        view.backups.error = Some(error);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn refresh_history(&mut self, cx: &mut Context<Self>) {
        self.history_generation = self.history_generation.wrapping_add(1);
        let generation = self.history_generation;
        self.history.loading = true;
        self.history.error = None;
        let backend = self.history_backend.clone();
        let task = cx
            .background_executor()
            .spawn(async move { backend.load() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                if view.history_generation != generation {
                    return;
                }
                view.history.loading = false;
                match result {
                    Ok(refresh) => {
                        view.apply_history_refresh(refresh);
                        view.history.save_error = None;
                    }
                    Err(error) => view.history.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn record_history(&mut self, kind: HistoryKind, cx: &mut Context<Self>) {
        self.history_generation = self.history_generation.wrapping_add(1);
        let generation = self.history_generation;
        let backend = self.history_backend.clone();
        let task = cx
            .background_executor()
            .spawn(async move { backend.record(kind) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(_) => {
                    view.history.save_error = None;
                    view.refresh_history(cx);
                }
                Err(error) => {
                    view.history.save_error = Some(error);
                    if view.history_generation == generation {
                        view.history.loading = false;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn apply_history_refresh(&mut self, refresh: HistoryRefresh) {
        self.history.history = refresh.history;
        self.recompute_intelligence_caches();
        self.history.utc_offset_seconds = refresh.utc_offset_seconds;
        self.history.loaded = true;
        self.history.loading = false;
        self.history.error = None;
    }

    fn apply_snapshot(&mut self, snapshot: Arc<[InstalledApp]>, cx: &mut Context<Self>) {
        let previous_id = self.selected_id.clone();
        let filter = self.filter.clone();
        let motion = theme::motion_spec(theme::effective_motion(cx));
        let now = cx.background_executor().now();
        let (visible_before, scroll_offset) = {
            let table = self.table.read(cx);
            (
                table.delegate().visible_rows_snapshot(),
                table
                    .vertical_scroll_handle
                    .0
                    .borrow()
                    .base_handle
                    .offset()
                    .y,
            )
        };
        self.snapshot = Some(snapshot.clone());
        self.runtime_advisories = None;
        self.runtime_group_motion = None;
        self.cleanup_runtime_list = GroupedList::default();
        self.enrichment_cache.clear();
        self.enrichment_in_flight = None;
        self.recompute_intelligence_caches();
        self.table.update(cx, |table, cx| {
            table.delegate_mut().replace_snapshot_with_motion(
                snapshot.clone(),
                filter,
                motion,
                now,
            );
            table.refresh(cx);
            let target = previous_id
                .as_deref()
                .and_then(|id| table.delegate().row_of_id(id))
                .or_else(|| (table.delegate().rows_count(cx) > 0).then_some(0));
            match target {
                Some(row) => table.set_selected_row(row, cx),
                None => table.clear_selection(cx),
            }
        });
        self.record_table_exits(visible_before, scroll_offset, motion, now, cx);
        self.normalize_selection(cx);
        self.reload_icons(snapshot, cx);
        cx.notify();
    }

    fn reload_icons(&mut self, snapshot: Arc<[InstalledApp]>, cx: &mut Context<Self>) {
        self.icon_generation = self.icon_generation.wrapping_add(1);
        let generation = self.icon_generation;
        let source = self.icon_source.clone();
        let task = cx
            .background_executor()
            .spawn(async move { source.load(snapshot) });
        self._icon_task = Some(cx.spawn(async move |this, cx| {
            let loaded = task.await;
            let _ = this.update(cx, |view, cx| {
                if view.icon_generation != generation {
                    return;
                }
                view.apply_icons(loaded, cx);
            });
        }));
    }

    fn apply_icons(&mut self, loaded: Vec<AppIcon>, cx: &mut Context<Self>) {
        let mut icons = BTreeMap::new();
        for icon in loaded {
            if let Some(texture) = texture_from_icon(&icon) {
                icons.insert(icon.app_id, texture);
            }
        }
        let icons = Arc::new(icons);
        self.icons = icons.clone();
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_icons(icons);
            table.refresh(cx);
        });
        cx.notify();
    }

    pub(crate) fn rebuild_rows(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter.clone();
        let preferred_id = self.selected_id.clone();
        let motion = theme::motion_spec(theme::effective_motion(cx));
        let now = cx.background_executor().now();
        let (visible_before, scroll_offset) = {
            let table = self.table.read(cx);
            (
                table.delegate().visible_rows_snapshot(),
                table
                    .vertical_scroll_handle
                    .0
                    .borrow()
                    .base_handle
                    .offset()
                    .y,
            )
        };
        self.table.update(cx, |table, cx| {
            table
                .delegate_mut()
                .set_filter_with_motion(filter, motion, now);
            table.refresh(cx);
            let target = preferred_id
                .as_deref()
                .and_then(|id| table.delegate().row_of_id(id))
                .or_else(|| (table.delegate().rows_count(cx) > 0).then_some(0));
            match target {
                Some(row) => table.set_selected_row(row, cx),
                None => table.clear_selection(cx),
            }
        });
        self.record_table_exits(visible_before, scroll_offset, motion, now, cx);
        self.normalize_selection(cx);
    }

    fn record_table_exits(
        &mut self,
        previous_visible: Vec<(usize, InstalledApp)>,
        scroll_offset: Pixels,
        motion: theme::MotionSpec,
        now: Instant,
        cx: &mut Context<Self>,
    ) {
        if motion.row_fade.is_zero() {
            self.table_exits.clear();
            return;
        }
        self.table_exits
            .retain(|exit| now.saturating_duration_since(exit.removed_at) < motion.row_fade);
        if previous_visible.is_empty() {
            return;
        }
        let current_ids = {
            let table = self.table.read(cx);
            let delegate = table.delegate();
            (0..delegate.rows_count(cx))
                .filter_map(|row| delegate.app_id_at(row))
                .map(str::to_string)
                .collect::<std::collections::HashSet<_>>()
        };
        for (row, app) in previous_visible {
            self.table_exits.retain(|exit| exit.app.id != app.id);
            if current_ids.contains(&app.id) {
                continue;
            }
            let top = metrics::TABLE_HEADER_HEIGHT
                + px(row as f32 * f32::from(metrics::TABLE_ROW_HEIGHT))
                + scroll_offset;
            let selected = self.selected_id.as_deref() == Some(app.id.as_str());
            self.table_exits.push(TableRowExit {
                selected,
                app,
                top,
                scroll_offset,
                removed_at: now,
            });
        }
    }

    fn normalize_selection(&mut self, cx: &mut Context<Self>) {
        let needs_first = {
            let table = self.table.read(cx);
            table.selected_row().is_none() && table.delegate().rows_count(cx) > 0
        };
        if needs_first {
            self.table
                .update(cx, |table, cx| table.set_selected_row(0, cx));
        }
        let selected = {
            let table = self.table.read(cx);
            table
                .selected_row()
                .and_then(|row| table.delegate().app_id_at(row))
                .map(str::to_string)
        };
        self.set_selected_id(selected);
        self.sync_delegate_selection(cx);
    }

    fn set_selected_id(&mut self, selected: Option<String>) {
        if self.selected_id != selected {
            self.details_scroll.set_offset(point(px(0.), px(0.)));
        }
        self.selected_id = selected;
    }

    fn sync_delegate_selection(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected_id.clone();
        self.table.update(cx, |table, cx| {
            if table.delegate().selected_id != selected {
                table.delegate_mut().selected_id = selected;
                cx.notify();
            }
        });
    }

    fn load_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.settings_backend.clone();
        let revision = self.settings_revision;
        let task = cx
            .background_executor()
            .spawn(async move { backend.load() });
        self._settings_load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.settings_loaded = true;
                if view.settings_revision != revision {
                    return;
                }
                match result {
                    Ok(settings) => {
                        view.settings_error = None;
                        let startup = settings.startup_page;
                        view.apply_settings(settings, window, cx);
                        if !view.user_navigated {
                            let target = InventoryPage::from_startup(startup);
                            if target != view.page {
                                view.page = target;
                                view.rebuild_rows(cx);
                                if view.page == InventoryPage::History {
                                    view.refresh_history(cx);
                                }
                                cx.notify();
                            }
                        }
                    }
                    Err(detail) => {
                        view.settings_error = Some(SettingsError {
                            kind: SettingsErrorKind::Load,
                            detail,
                        });
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn start_appearance_watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.appearance_source.clone();
        self._appearance_task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                let source = source.clone();
                let snapshot = cx
                    .background_executor()
                    .spawn(async move { source.snapshot() })
                    .await;
                let alive = this.update_in(cx, |view, window, cx| {
                    if view.system_appearance != snapshot {
                        view.system_appearance = snapshot;
                        view.apply_resolved_appearance(window, cx);
                        view.sync_color_pickers(window, cx);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
            }
        }));
    }

    fn apply_resolved_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.resolved_appearance = self.settings.appearance().resolve(&self.system_appearance);
        theme::apply_appearance(&self.resolved_appearance, Some(window), cx);
    }

    fn sync_color_pickers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let base = self.settings.base_palette.seed();
        let accent = self.settings.accent.seed(self.system_appearance.accent);
        self.base_picker.update(cx, |picker, cx| {
            picker.set_value(theme::color(base.rgb()), window, cx);
        });
        self.accent_picker.update(cx, |picker, cx| {
            picker.set_value(theme::color(accent.rgb()), window, cx);
        });
    }

    fn apply_settings(
        &mut self,
        settings: UiSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = settings.normalized();
        let locale = settings
            .language
            .map(Locale::from)
            .unwrap_or(self.default_locale);
        let widths_changed = self.settings.column_widths != settings.column_widths;
        let visible_cols_changed = self.settings.visible_columns != settings.visible_columns;
        let details_layout_changed = self.settings.details_pane_visible
            != settings.details_pane_visible
            || self.settings.details_pane_width != settings.details_pane_width;
        self.settings = settings;
        let update_route = self
            .settings
            .updates
            .mirror_or_proxy
            .clone()
            .unwrap_or_default();
        self.update_route_input.update(cx, |input, cx| {
            input.set_value(update_route, window, cx);
        });
        let update_proxy = self.settings.updates.proxy.clone().unwrap_or_default();
        self.update_proxy_input.update(cx, |input, cx| {
            input.set_value(update_proxy, window, cx);
        });
        self.portable_root_error = None;
        self.update_route_error = None;
        self.update_proxy_error = None;
        self.update_locale(locale, window, cx);
        self.apply_resolved_appearance(window, cx);
        self.sync_color_pickers(window, cx);
        if widths_changed || visible_cols_changed {
            let widths = self.settings.column_widths;
            let visible = self.settings.visible_columns;
            self.table.update(cx, |table, cx| {
                table.delegate_mut().set_column_widths(widths);
                table.delegate_mut().set_visible_columns(visible);
                table.refresh(cx);
            });
        }
        if details_layout_changed {
            self.details_motion = None;
            self.update_column_fit(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn sync_visible_columns(&mut self, cx: &mut Context<Self>) {
        let visible = self.settings.visible_columns;
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_visible_columns(visible);
            table.refresh(cx);
        });
    }

    pub(crate) fn visible_apps_snapshot(&self, cx: &App) -> Vec<InstalledApp> {
        let table = self.table.read(cx);
        let delegate = table.delegate();
        (0..delegate.rows.len())
            .filter_map(|row| delegate.app_at(row).cloned())
            .collect()
    }

    fn update_locale(&mut self, locale: Locale, window: &mut Window, cx: &mut Context<Self>) {
        if self.locale == locale {
            return;
        }
        self.locale = locale;
        let placeholder = locale.strings().search_placeholder.clone();
        self.search.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
        });
        let settings_placeholder = locale.strings().settings_search_placeholder.clone();
        self.settings_search.update(cx, |input, cx| {
            input.set_placeholder(settings_placeholder, window, cx);
        });
        let portable_placeholder = locale.strings().settings_portable_placeholder.clone();
        self.portable_root_input.update(cx, |input, cx| {
            input.set_placeholder(portable_placeholder, window, cx);
        });
        let update_route_placeholder = locale.strings().settings_update_route_placeholder.clone();
        self.update_route_input.update(cx, |input, cx| {
            input.set_placeholder(update_route_placeholder, window, cx);
        });
        let update_proxy_placeholder = locale
            .strings()
            .settings_update_network_proxy_placeholder
            .clone();
        self.update_proxy_input.update(cx, |input, cx| {
            input.set_placeholder(update_proxy_placeholder, window, cx);
        });
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_locale(locale);
            table.refresh(cx);
        });
        if let Some(Modal::Leftovers { view, .. }) = &self.modal {
            view.update(cx, |view, cx| view.set_locale(locale, cx));
        }
        if let Some(detached) = &self.detached_review {
            detached
                .view
                .update(cx, |view, cx| view.set_locale(locale, cx));
        }
        let scan_target_placeholder = locale.strings().scan_target_placeholder.clone();
        self.scan_target_input.update(cx, |input, cx| {
            input.set_placeholder(scan_target_placeholder, window, cx);
        });
        cx.notify();
    }

    pub(crate) fn set_language_preference(
        &mut self,
        language: AppLanguage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.language = Some(language);
        self.update_locale(Locale::from(language), window, cx);
        self.note_settings_changed(cx);
    }

    fn set_theme_preference(
        &mut self,
        theme: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut appearance = self.settings.appearance();
        appearance.theme = theme;
        self.set_appearance_preference(appearance, window, cx);
    }

    fn set_base_palette_preference(
        &mut self,
        base_palette: BasePalettePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut appearance = self.settings.appearance();
        appearance.base_palette = base_palette;
        self.set_appearance_preference(appearance, window, cx);
    }

    fn set_surface_pattern_preference(
        &mut self,
        surface_pattern: SurfacePattern,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut appearance = self.settings.appearance();
        appearance.surface_pattern = surface_pattern;
        self.set_appearance_preference(appearance, window, cx);
    }

    fn set_accent_preference(
        &mut self,
        accent: AccentPreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut appearance = self.settings.appearance();
        appearance.accent = accent;
        self.set_appearance_preference(appearance, window, cx);
    }

    fn set_material_preference(
        &mut self,
        material: WindowMaterialPreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut appearance = self.settings.appearance();
        appearance.material = material;
        self.set_appearance_preference(appearance, window, cx);
    }

    fn set_motion_preference(
        &mut self,
        motion: MotionPreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut appearance = self.settings.appearance();
        appearance.motion = motion;
        self.set_appearance_preference(appearance, window, cx);
    }

    fn set_appearance_preference(
        &mut self,
        appearance: AppearanceSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.appearance() == appearance {
            return;
        }
        self.settings.set_appearance(appearance);
        self.apply_resolved_appearance(window, cx);
        self.sync_color_pickers(window, cx);
        self.note_settings_changed(cx);
    }

    fn reset_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let defaults = AppearanceSettings::default();
        if self.settings.appearance() == defaults {
            return;
        }
        self.settings.set_appearance(defaults);
        self.apply_resolved_appearance(window, cx);
        self.sync_color_pickers(window, cx);
        self.note_settings_changed(cx);
    }

    fn apply_column_widths(&mut self, widths: &[Pixels], cx: &mut Context<Self>) {
        let Some(reported) = column_widths_from_pixels(widths) else {
            return;
        };
        let live = self.column_resize.take();
        let (current_display, current_preferred) = {
            let delegate = self.table.read(cx).delegate();
            (delegate.display_column_widths(), delegate.column_widths)
        };
        if live.is_some() {
            // A live drag already applied the paired layout; the event only
            // closes the gesture, so persist what the view already displays.
            self.settings.column_widths = current_preferred;
            self.note_settings_changed(cx);
            return;
        }
        if reported == current_display {
            return;
        }
        let previous = self.settings.column_widths;
        let updated = self
            .table
            .read(cx)
            .delegate()
            .preferred_widths_after_resize(reported);
        self.settings.column_widths = updated;
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_column_widths(updated);
            // The component reported only the column left of the divider;
            // rebuilding applies the splitter result to both sides.
            table.refresh(cx);
        });
        if updated != previous {
            self.note_settings_changed(cx);
        } else {
            cx.notify();
        }
    }

    /// Keeps a divider drag paired while the pointer is still down.
    ///
    /// The table component's resize handle changes only the column on the
    /// left of the divider and reports it on release. Re-deriving both sides
    /// from the gesture baseline on every live change makes the boundary and
    /// the column on its right follow the pointer immediately.
    fn reconcile_live_column_resize(
        &mut self,
        table_entity: &Entity<TableState<AppTable>>,
        cx: &mut Context<Self>,
    ) {
        let (before_display, before_preferred, available, live) = {
            let table = table_entity.read(cx);
            let delegate = table.delegate();
            let mut live = [0_u16; COLUMNS.len()];
            for (index, slot) in live.iter_mut().enumerate() {
                let Some(width) = table.col_width(index) else {
                    return;
                };
                *slot = pixel_to_width(width);
            }
            (
                delegate.display_column_widths(),
                delegate.column_widths,
                delegate.available_width,
                ColumnWidths::from_array(live),
            )
        };
        let before_values = before_display.to_array();
        let live_values = live.to_array();
        let mut changed = None;
        for index in 0..COLUMNS.len() {
            if before_values[index] == live_values[index] {
                continue;
            }
            if changed.is_some() {
                // More than one column moving is not the component's
                // single-column resize; leave it alone.
                self.column_resize = None;
                return;
            }
            changed = Some(index);
        }
        let Some(index) = changed else {
            return;
        };

        let (baseline_display, baseline_preferred) = match self.column_resize {
            Some(state) if state.index == index && state.last_display == before_display => {
                (state.baseline_display, state.baseline_preferred)
            }
            _ => (before_display, before_preferred),
        };
        let delta = i32::from(live_values[index]) - i32::from(baseline_display.to_array()[index]);
        let after_display = split_column_resize(baseline_display, index, delta, available);
        let after_preferred = if baseline_display == baseline_preferred {
            after_display.clamped()
        } else {
            preferences_for_fitted_display(after_display, baseline_preferred, available)
        };
        self.column_resize = Some(LiveColumnResize {
            index,
            baseline_display,
            baseline_preferred,
            last_display: after_display,
        });
        self.settings.column_widths = after_preferred;
        table_entity.update(cx, |table, cx| {
            table.delegate_mut().set_column_widths(after_preferred);
            table.refresh(cx);
        });
    }

    pub(crate) fn reset_column_widths(&mut self, cx: &mut Context<Self>) {
        self.column_resize = None;
        let defaults = ColumnWidths::default();
        if self.settings.column_widths == defaults {
            return;
        }
        self.settings.column_widths = defaults;
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_column_widths(defaults);
            table.refresh(cx);
        });
        self.note_settings_changed(cx);
    }

    fn details_pane_width_at(&self, now: Instant, motion: EffectiveMotion) -> f32 {
        let spec = theme::motion_spec(motion);
        let Some(active) = self.details_motion else {
            return if self.settings.details_pane_visible {
                f32::from(self.settings.details_pane_width)
            } else {
                0.0
            };
        };
        let total = spec.details_reflow.max(spec.details_fade);
        if theme::motion_progress(active.started_at, now, total) >= 1.0 {
            return if self.settings.details_pane_visible {
                active.to_width
            } else {
                0.0
            };
        }
        if spec.details_reflow.is_zero() {
            return if active.opening {
                active.to_width
            } else {
                active.from_width
            };
        }
        let progress = theme::ease_out_cubic(theme::motion_progress(
            active.started_at,
            now,
            spec.details_reflow,
        ));
        active.from_width + (active.to_width - active.from_width) * progress
    }

    pub(crate) fn set_details_pane_visible(
        &mut self,
        visible: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.details_pane_visible == visible {
            return;
        }
        let now = cx.background_executor().now();
        let motion = theme::effective_motion(cx);
        let spec = theme::motion_spec(motion);
        let from_width = self.details_pane_width_at(now, motion);
        let to_width = if visible {
            f32::from(self.settings.details_pane_width)
        } else {
            0.0
        };
        self.settings.details_pane_visible = visible;
        self.details_motion = if spec.details_reflow.is_zero() && spec.details_fade.is_zero() {
            None
        } else {
            Some(DetailsPaneMotion {
                started_at: now,
                from_width,
                to_width,
                opening: visible,
            })
        };
        self.update_column_fit(window, cx);
        self.note_settings_changed(cx);
    }

    fn details_pane_frame(&mut self, now: Instant, motion: EffectiveMotion) -> Option<(f32, f32)> {
        let spec = theme::motion_spec(motion);
        let Some(active) = self.details_motion else {
            return self
                .settings
                .details_pane_visible
                .then(|| (f32::from(self.settings.details_pane_width), 1.0));
        };
        let total = spec.details_reflow.max(spec.details_fade);
        if theme::motion_progress(active.started_at, now, total) >= 1.0 {
            self.details_motion = None;
            return self
                .settings
                .details_pane_visible
                .then(|| (f32::from(self.settings.details_pane_width), 1.0));
        }
        let width = if spec.details_reflow.is_zero() {
            if active.opening {
                active.to_width
            } else {
                active.from_width
            }
        } else {
            let progress = theme::ease_out_cubic(theme::motion_progress(
                active.started_at,
                now,
                spec.details_reflow,
            ));
            active.from_width + (active.to_width - active.from_width) * progress
        };
        let fade_progress = if spec.details_fade.is_zero() {
            1.0
        } else {
            theme::ease_out_cubic(theme::motion_progress(
                active.started_at,
                now,
                spec.details_fade,
            ))
        };
        let opacity = if active.opening {
            fade_progress
        } else {
            1.0 - fade_progress
        };
        Some((width.max(0.0), opacity.clamp(0.0, 1.0)))
    }

    pub(crate) fn update_column_fit(&mut self, window: &Window, cx: &mut Context<Self>) {
        let viewport = f32::from(window.viewport_size().width);
        let details_w = if self.settings.details_pane_visible {
            f32::from(self.settings.details_pane_width)
        } else {
            0.0
        };
        let available = viewport - details_w;
        let available = (available > 0.).then(|| px(available));
        self.table.update(cx, |table, cx| {
            if table.delegate_mut().set_available_width(available) {
                table.refresh(cx);
            }
        });
    }

    fn record_window_placement(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.persist_window_bounds
            || !self.settings_loaded
            || !self.settings.remember_window_placement
        {
            return;
        }
        let wb = window.window_bounds();
        let maximized = matches!(wb, WindowBounds::Maximized(_));
        let bounds = wb.get_bounds();
        let width = f32::from(bounds.size.width).round().max(0.) as u32;
        let height = f32::from(bounds.size.height).round().max(0.) as u32;
        if width < unis_core::WINDOW_MIN_WIDTH || height < unis_core::WINDOW_MIN_HEIGHT {
            return;
        }
        let placement = unis_core::WindowPlacement {
            x: f32::from(bounds.origin.x).round() as i32,
            y: f32::from(bounds.origin.y).round() as i32,
            width,
            height,
            maximized,
        }
        .clamped();
        if self.settings.window_placement == Some(placement) {
            return;
        }
        self.settings.window_placement = Some(placement);
        self.note_settings_changed(cx);
    }

    fn reset_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_settings(UiSettings::default(), window, cx);
        self.settings_revision = self.settings_revision.wrapping_add(1);
        self.enqueue_settings_write(SettingsWrite::Reset, cx);
        cx.notify();
    }

    pub(crate) fn note_settings_changed(&mut self, cx: &mut Context<Self>) {
        self.settings_revision = self.settings_revision.wrapping_add(1);
        let snapshot = Box::new(self.settings.clone());
        self.enqueue_settings_write(SettingsWrite::Save(snapshot), cx);
        cx.notify();
    }

    fn enqueue_settings_write(&mut self, write: SettingsWrite, cx: &mut Context<Self>) {
        let previous = self._settings_save_task.take();
        let backend = self.settings_backend.clone();
        self._settings_save_task = Some(cx.spawn(async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let task = cx.background_executor().spawn(async move {
                match write {
                    SettingsWrite::Save(settings) => backend
                        .save(&settings)
                        .map_err(|detail| (SettingsErrorKind::Save, detail)),
                    SettingsWrite::Reset => backend
                        .reset()
                        .map_err(|detail| (SettingsErrorKind::Reset, detail)),
                }
            });
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => view.settings_error = None,
                    Err((kind, detail)) => {
                        view.settings_error = Some(SettingsError { kind, detail });
                    }
                }
                cx.notify();
            });
        }));
    }

    fn toggle_locale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.locale.toggled();
        self.set_language_preference(next.into(), window, cx);
    }

    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = if cx.theme().is_dark() {
            ThemePreference::Light
        } else {
            ThemePreference::Dark
        };
        self.set_theme_preference(next, window, cx);
    }

    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.query.clear();
        self.filter.quick = unis_core::QuickFilter::All;
        self.search.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.rebuild_rows(cx);
        self.search.update(cx, |input, cx| {
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Focus the visible search field of the active page, or the page root
    /// when the page has no search field of its own.
    fn focus_active_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.page {
            InventoryPage::Settings => {
                self.settings_search.update(cx, |input, cx| {
                    input.focus(window, cx);
                });
            }
            InventoryPage::Cleanup if self.cleanup_section == CleanupSection::Leftovers => {
                if self.cleanup_exact_scan_open {
                    self.scan_target_input.update(cx, |input, cx| {
                        input.focus(window, cx);
                    });
                } else {
                    self.page_focus.focus(window, cx);
                }
            }
            InventoryPage::Cleanup | InventoryPage::History => {
                self.page_focus.focus(window, cx);
            }
            _ => {
                self.search.update(cx, |input, cx| {
                    input.focus(window, cx);
                });
            }
        }
    }

    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some() {
            return;
        }
        if self.page == InventoryPage::Cleanup && self.cleanup_section == CleanupSection::Leftovers
        {
            self.cleanup_exact_scan_open = true;
        }
        self.focus_active_search(window, cx);
        cx.notify();
    }

    /// Switch to the page that lists `app_id`, select it, and scroll it into view.
    pub(crate) fn locate_app_by_id(
        &mut self,
        app_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(app) = self
            .snapshot
            .as_deref()
            .and_then(|apps| apps.iter().find(|app| app.id == app_id))
            .cloned()
        else {
            return;
        };
        let page = if app.system_component {
            InventoryPage::SystemComponents
        } else if app.is_update {
            InventoryPage::Updates
        } else if matches!(app.source, AppSource::Appx { .. }) {
            InventoryPage::StoreApps
        } else {
            InventoryPage::Software
        };
        self.filter.query.clear();
        self.filter.quick = unis_core::QuickFilter::All;
        self.search.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.select_page(page, window, cx);
        self.set_selected_id(Some(app_id.to_string()));
        self.rebuild_rows(cx);
        if let Some(row) = self.table.read(cx).delegate().row_of_id(app_id) {
            self.table.update(cx, |table, cx| {
                table.set_selected_row(row, cx);
                table.scroll_to_row(row, cx);
            });
            self.sync_delegate_selection(cx);
        }
        cx.notify();
    }

    pub(crate) fn record_navigation(&mut self, location: InventoryLocation) {
        if self.navigation_history.get(self.navigation_index) == Some(&location) {
            return;
        }
        self.navigation_history.truncate(self.navigation_index + 1);
        self.navigation_history.push(location);
        if self.navigation_history.len() > 128 {
            self.navigation_history.remove(0);
        }
        self.navigation_index = self.navigation_history.len().saturating_sub(1);
    }

    fn select_page(&mut self, page: InventoryPage, window: &mut Window, cx: &mut Context<Self>) {
        self.user_navigated = true;
        if self.page == page {
            return;
        }
        let location = if page == InventoryPage::Settings {
            InventoryLocation::Settings(self.settings_category)
        } else if page == InventoryPage::Cleanup {
            InventoryLocation::Cleanup(self.cleanup_section)
        } else {
            InventoryLocation::Page(page)
        };
        self.record_navigation(location);
        self.apply_page(page, window, cx);
    }

    fn apply_page(&mut self, page: InventoryPage, window: &mut Window, cx: &mut Context<Self>) {
        let list_focused = self.search.read(cx).focus_handle(cx).is_focused(window)
            || self.table.read(cx).focus_handle(cx).is_focused(window);
        let auxiliary_focused = self
            .settings_search
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
            || self
                .scan_target_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
        let previous = self.page;
        if previous.category().is_some()
            && let Some(selected) = &self.selected_id
        {
            self.page_selection.insert(previous, selected.clone());
        }
        let preferred = self.page_selection.get(&page).cloned();
        let direction = (page.index() as f32 - previous.index() as f32).signum();
        let spec = theme::motion_spec(theme::effective_motion(cx));
        let now = cx.background_executor().now();
        self.page = page;
        self.settings_motion = None;
        self.page_motion = (!spec.page_fade.is_zero()).then_some(PageMotion {
            started_at: now,
            direction,
        });
        if let Some(category) = page.category() {
            self.filter.category = category;
            if category == AppCategory::StoreApps
                && matches!(
                    self.filter.quick,
                    unis_core::QuickFilter::MsiOnly | unis_core::QuickFilter::ExeOnly
                )
            {
                self.filter.quick = unis_core::QuickFilter::All;
            }
            self.set_selected_id(preferred);
            self.rebuild_rows(cx);
        }
        // Search fields and the table unmount when switching between list and
        // non-list pages; hand focus to the page root so shortcuts keep
        // working without stealing focus from the tab that was just clicked.
        let target_hides_list = matches!(
            page,
            InventoryPage::Settings | InventoryPage::History | InventoryPage::Cleanup
        );
        if (target_hides_list && (list_focused || auxiliary_focused))
            || (page.category().is_some() && auxiliary_focused)
        {
            self.page_focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn navigate_history(
        &mut self,
        direction: NavigationDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal.is_some() {
            if direction == NavigationDirection::Back {
                self.dismiss_modal(window, cx);
            }
            return;
        }
        let next_index = match direction {
            NavigationDirection::Back => self.navigation_index.checked_sub(1),
            NavigationDirection::Forward => {
                let next = self.navigation_index + 1;
                (next < self.navigation_history.len()).then_some(next)
            }
        };
        let Some(next_index) = next_index else {
            return;
        };
        let Some(location) = self.navigation_history.get(next_index).copied() else {
            return;
        };
        self.navigation_index = next_index;
        match location {
            InventoryLocation::Page(page) => self.apply_page(page, window, cx),
            InventoryLocation::Settings(category) => {
                if self.page != InventoryPage::Settings {
                    self.apply_page(InventoryPage::Settings, window, cx);
                }
                self.apply_settings_category(category, cx);
            }
            InventoryLocation::Cleanup(section) => {
                if self.page != InventoryPage::Cleanup {
                    self.apply_page(InventoryPage::Cleanup, window, cx);
                }
                self.apply_cleanup_section(section, cx);
            }
        }
    }

    fn step_page(&mut self, backwards: bool, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.page.step(backwards);
        self.select_page(next, window, cx);
    }

    fn store_leftover_session(
        &mut self,
        rescan: &LeftoverRescan,
        session: &LeftoverPreviewSession,
    ) {
        let empty = session.preview().is_empty();
        match rescan {
            LeftoverRescan::Global => {
                self.leftover_cache.global = (!empty).then(|| session.clone());
            }
            LeftoverRescan::Target(target) => {
                let key = leftover_target_key(target);
                if empty {
                    self.leftover_cache.targets.remove(&key);
                    return;
                }
                if self.leftover_cache.targets.len() >= MAX_CACHED_TARGET_SCANS
                    && !self.leftover_cache.targets.contains_key(&key)
                    && let Some(oldest) = self.leftover_cache.targets.keys().next().cloned()
                {
                    self.leftover_cache.targets.remove(&oldest);
                }
                self.leftover_cache.targets.insert(key, session.clone());
            }
            LeftoverRescan::AfterUninstall { .. } | LeftoverRescan::Observation { .. } => {}
        }
    }

    pub(crate) fn clear_leftover_cache(&mut self) {
        self.leftover_cache = LeftoverScanCache::default();
        self.detached_review = None;
        self.cleanup_leftover_review = None;
        self.cleanup_leftover_origin_inline = false;
    }

    pub(crate) fn has_cached_global_scan(&self) -> bool {
        self.leftover_cache.global.is_some()
    }

    fn open_ownership_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.active().is_some() {
            return;
        }
        let strings = self.locale.strings();
        let placeholder = strings.owner_path_placeholder.clone();
        let filter_placeholder = strings.owner_window_filter_placeholder.clone();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let window_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder(filter_placeholder));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this: &mut Self, _input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit_ownership_path(cx);
                }
            },
        );
        self._subscriptions.push(subscription);
        let filter_sub = cx.subscribe(&window_filter, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        self._subscriptions.push(filter_sub);
        self.modal = Some(Modal::OwnershipLookup {
            input: input.clone(),
            window_filter,
            error: None,
            busy: false,
        });
        self.modal_focus.focus(window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        self.refresh_owner_windows(cx);
        cx.notify();
    }

    pub(crate) fn refresh_owner_windows(&mut self, cx: &mut Context<Self>) {
        self.owner_windows_generation = self.owner_windows_generation.wrapping_add(1);
        let generation = self.owner_windows_generation;
        self.owner_windows = None;
        let actions = self.actions.clone();
        let task = cx
            .background_executor()
            .spawn(async move { actions.list_owner_windows() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                if view.owner_windows_generation != generation {
                    return;
                }
                view.owner_windows = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn submit_ownership_path(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.modal, Some(Modal::OwnershipLookup { .. })) {
            return;
        }
        let path = {
            let Some(Modal::OwnershipLookup {
                input, error, busy, ..
            }) = &mut self.modal
            else {
                return;
            };
            if *busy {
                return;
            }
            let value = input.read(cx).value().trim().to_string();
            if value.is_empty() {
                *error = Some(self.locale.strings().owner_empty_error.clone());
                cx.notify();
                return;
            }
            value
        };
        self.start_owner_lookup(OwnerQuery::Path(path), None, cx);
    }

    pub(crate) fn lookup_owner_window(&mut self, window_info: OwnerWindow, cx: &mut Context<Self>) {
        let Some(Modal::OwnershipLookup { busy, .. }) = &self.modal else {
            return;
        };
        if *busy {
            return;
        }
        self.start_owner_lookup(OwnerQuery::Window(window_info), None, cx);
    }

    pub(crate) fn start_window_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.active().is_some() {
            return;
        }
        if matches!(self.modal, Some(Modal::Leftovers { .. }))
            && let Some(Modal::Leftovers {
                view,
                app_name,
                reboot_required,
                rescan,
                freshness,
                cleanup,
            }) = self.modal.take()
            && Self::should_retain_review(&view, &cleanup, cx)
        {
            self.detach_review(
                view,
                app_name,
                reboot_required,
                rescan,
                freshness,
                cleanup,
                cx,
            );
        }
        if !matches!(self.modal, Some(Modal::OwnershipLookup { .. })) {
            self.open_ownership_dialog(window, cx);
        }
        if let Some(Modal::OwnershipLookup { busy, error, .. }) = &mut self.modal {
            if *busy {
                return;
            }
            *busy = true;
            *error = None;
        }
        self.ownership_generation = self.ownership_generation.wrapping_add(1);
        let generation = self.ownership_generation;
        let strings = self.locale.strings();
        let copy = WindowPickerCopy {
            hint: strings.owner_picker_hud_hint.clone(),
            untitled: strings.owner_picker_hud_untitled.clone(),
            move_cursor: strings.owner_picker_hud_move.clone(),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let actions = self.actions.clone();
        let handle = window.window_handle();
        // Minimize unis so popups sitting behind the main window are unobstructed.
        // GPUI's headless TestWindow leaves `minimize` unimplemented.
        #[cfg(not(test))]
        window.minimize_window();
        let task = cx
            .background_executor()
            .spawn(async move { actions.pick_owner_window(&cancel, copy) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = handle.update(cx, |_, window, cx| {
                #[cfg(not(test))]
                window.activate_window();
                let _ = this.update(cx, |view, cx| {
                    if view.ownership_generation != generation {
                        return;
                    }
                    match result {
                        Ok(Some(lookup)) => {
                            view.modal = Some(Modal::OwnershipResult {
                                lookup: Box::new(lookup),
                                notice: None,
                                reveal_error: None,
                            });
                            view.modal_focus.focus(window, cx);
                        }
                        Ok(None) => {
                            if let Some(Modal::OwnershipLookup { busy, .. }) = &mut view.modal {
                                *busy = false;
                            }
                            view.modal_focus.focus(window, cx);
                        }
                        Err(message) => {
                            if let Some(Modal::OwnershipLookup { busy, error, .. }) =
                                &mut view.modal
                            {
                                *busy = false;
                                *error = Some(message);
                            }
                            view.modal_focus.focus(window, cx);
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn handle_external_drop(
        &mut self,
        paths: &[std::path::PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(first) = paths.first() else {
            return;
        };
        if self.tasks.active().is_some() {
            let strings = self.locale.strings();
            self.tasks.show_outcome(TaskOutcome::new(
                NoticeTone::Info,
                strings.owner_dialog_title.clone(),
                strings.owner_drop_busy_notice.clone(),
            ));
            cx.notify();
            return;
        }
        let path_text = first.to_string_lossy().into_owned();
        let notice = if paths.len() > 1 {
            Some(Strings::fill(
                &self.locale.strings().owner_drop_multi_notice,
                &[("count", &paths.len().to_string())],
            ))
        } else {
            None
        };
        if let Some(review) = self.cleanup_leftover_review.take() {
            self.cleanup_leftover_origin_inline = false;
            if Self::should_retain_review(&review.view, &review.cleanup, cx) {
                self.detach_review(
                    review.view,
                    review.app_name,
                    review.reboot_required,
                    review.rescan,
                    review.freshness,
                    review.cleanup,
                    cx,
                );
            } else {
                self.detached_review
                    .take_if(|detached| detached.rescan.same_target(&review.rescan));
            }
        }
        if matches!(self.modal, Some(Modal::Leftovers { .. }))
            && let Some(Modal::Leftovers {
                view,
                app_name,
                reboot_required,
                rescan,
                freshness,
                cleanup,
            }) = self.modal.take()
            && Self::should_retain_review(&view, &cleanup, cx)
        {
            self.detach_review(
                view,
                app_name,
                reboot_required,
                rescan,
                freshness,
                cleanup,
                cx,
            );
        }
        if !matches!(self.modal, Some(Modal::OwnershipLookup { .. })) {
            self.open_ownership_dialog(window, cx);
        }
        if let Some(Modal::OwnershipLookup { input, .. }) = &self.modal {
            input.update(cx, |input, cx| {
                input.set_value(path_text.clone(), window, cx);
            });
        }
        self.start_owner_lookup(OwnerQuery::Path(path_text), notice, cx);
    }

    fn start_owner_lookup(
        &mut self,
        query: OwnerQuery,
        notice: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(Modal::OwnershipLookup { busy, error, .. }) = &mut self.modal else {
            return;
        };
        *busy = true;
        *error = None;
        self.ownership_generation = self.ownership_generation.wrapping_add(1);
        let generation = self.ownership_generation;
        let actions = self.actions.clone();
        let task = cx.background_executor().spawn(async move {
            match query {
                OwnerQuery::Path(path) => actions.lookup_owner_path(&path),
                OwnerQuery::Window(window) => actions.lookup_owner_window(&window),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                if view.ownership_generation != generation {
                    return;
                }
                match result {
                    Ok(lookup) => {
                        if matches!(view.modal, Some(Modal::OwnershipLookup { .. })) {
                            view.modal = Some(Modal::OwnershipResult {
                                lookup: Box::new(lookup),
                                notice,
                                reveal_error: None,
                            });
                        }
                    }
                    Err(message) => {
                        if let Some(Modal::OwnershipLookup { busy, error, .. }) = &mut view.modal {
                            *busy = false;
                            *error = Some(message);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn reveal_owner_path(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        if let Some(Modal::OwnershipResult { reveal_error, .. }) = &mut self.modal {
            *reveal_error = None;
        }
        let actions = self.actions.clone();
        let task = cx
            .background_executor()
            .spawn(async move { actions.reveal_in_explorer(&path) });
        cx.spawn(async move |this, cx| {
            if let Err(detail) = task.await {
                let _ = this.update(cx, |view, cx| {
                    if let Some(Modal::OwnershipResult { reveal_error, .. }) = &mut view.modal {
                        *reveal_error = Some(detail);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn start_observation_scan(
        &mut self,
        observation: OwnerObservation,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tasks.active().is_some() {
            return;
        }
        self.modal = None;
        let title = self
            .locale
            .strings()
            .owner_scan_associations_running
            .clone();
        let actions = self.actions.clone();
        let scan_obs = observation.clone();
        self.spawn_scan_flow(
            title,
            false,
            cx,
            move |cancel, progress| actions.scan_associated_leftovers(&scan_obs, cancel, progress),
            move |view, result, cx| {
                view.finish_observation_scan(observation, label, result, cx);
            },
        );
        self.task_focus.focus(window, cx);
    }

    fn finish_observation_scan(
        &mut self,
        observation: OwnerObservation,
        label: String,
        result: Result<LeftoverPreviewSession, ScanActionError>,
        cx: &mut Context<Self>,
    ) {
        let strings = self.locale.strings();
        match result {
            Ok(session) => {
                let rescan = LeftoverRescan::Observation(Box::new(observation));
                self.surface_or_store_scan_result(label, session, false, rescan, cx);
            }
            Err(ScanActionError::Cancelled(phase)) => {
                let phase = scan_phase_label(strings, phase);
                let body =
                    Strings::fill(&strings.scan_cancelled_dialog_notice, &[("phase", &phase)]);
                self.tasks.show_outcome(
                    TaskOutcome::new(
                        NoticeTone::Info,
                        strings.task_scan_cancelled_title.clone(),
                        body,
                    )
                    .with_retry(ScanRetry::Observation {
                        observation: Box::new(observation),
                        label,
                    }),
                );
            }
            Err(ScanActionError::Failed(error)) => {
                let body = Strings::fill(&strings.scan_failed_body, &[("detail", &error)]);
                self.tasks.show_outcome(
                    TaskOutcome::new(NoticeTone::Warning, strings.scan_failed_title.clone(), body)
                        .with_retry(ScanRetry::Observation {
                            observation: Box::new(observation),
                            label,
                        }),
                );
            }
        }
        cx.notify();
    }

    pub(crate) fn open_owner_uninstall(
        &mut self,
        app_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app = self
            .snapshot
            .as_ref()
            .and_then(|apps| apps.iter().find(|app| app.id == app_id).cloned());
        if let Some(app) = app {
            self.open_uninstall_dialog(app, window, cx);
        }
    }

    pub(crate) fn review_orphan_candidate(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_target_scan(name, window, cx);
    }

    pub(crate) fn submit_cleanup_target_scan(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tasks.active().is_some() {
            return;
        }
        let target = self.scan_target_input.read(cx).value().trim().to_string();
        if target.is_empty() {
            self.cleanup_exact_scan_open = true;
            self.scan_target_error = Some(self.locale.strings().scan_empty_error.clone());
            cx.notify();
            return;
        }
        self.scan_target_error = None;
        self.start_target_scan(target, window, cx);
    }

    pub(crate) fn toggle_cleanup_exact_scan(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cleanup_exact_scan_open = !self.cleanup_exact_scan_open;
        if self.cleanup_exact_scan_open {
            self.scan_target_input
                .update(cx, |input, cx| input.focus(window, cx));
        } else {
            self.scan_target_error = None;
            self.page_focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn start_target_leftover_scan(
        &mut self,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_target_scan(target, window, cx);
    }

    fn start_target_scan(&mut self, target: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.active().is_some() {
            return;
        }
        self.modal = None;
        let title = self.locale.strings().scan_running_title.clone();
        let actions = self.actions.clone();
        let scan_target = target.clone();
        self.spawn_scan_flow(
            title,
            false,
            cx,
            move |cancel, progress| {
                actions.scan_uninstalled_leftovers(&scan_target, cancel, progress)
            },
            move |view, result, cx| {
                view.finish_manual_leftover_scan(target, result, cx);
            },
        );
        self.task_focus.focus(window, cx);
    }

    fn finish_manual_leftover_scan(
        &mut self,
        app_name: String,
        result: Result<LeftoverPreviewSession, ScanActionError>,
        cx: &mut Context<Self>,
    ) {
        let strings = self.locale.strings();
        match result {
            Ok(session) => {
                let rescan = LeftoverRescan::Target(app_name.clone());
                self.store_leftover_session(&rescan, &session);
                if self.page == InventoryPage::Cleanup {
                    if session.preview().is_empty() {
                        self.detached_review
                            .take_if(|review| review.rescan.same_target(&rescan));
                        self.cleanup_leftover_review = None;
                        self.cleanup_leftover_origin_inline = false;
                        self.tasks.show_outcome(TaskOutcome::new(
                            NoticeTone::Info,
                            strings.leftover_empty_title.clone(),
                            strings.leftover_empty_body.clone(),
                        ));
                    } else {
                        self.show_cleanup_leftover_inline(
                            app_name,
                            session,
                            false,
                            rescan,
                            ReviewFreshness::Fresh,
                            cx,
                        );
                    }
                } else {
                    self.surface_or_store_scan_result(app_name, session, false, rescan, cx);
                }
            }
            Err(ScanActionError::Cancelled(phase)) => {
                let phase = scan_phase_label(strings, phase);
                let body =
                    Strings::fill(&strings.scan_cancelled_dialog_notice, &[("phase", &phase)]);
                self.tasks.show_outcome(
                    TaskOutcome::new(
                        NoticeTone::Info,
                        strings.task_scan_cancelled_title.clone(),
                        body,
                    )
                    .with_retry(ScanRetry::Target(app_name)),
                );
            }
            Err(ScanActionError::Failed(error)) => {
                let body = Strings::fill(&strings.scan_failed_body, &[("detail", &error)]);
                self.tasks.show_outcome(
                    TaskOutcome::new(NoticeTone::Warning, strings.scan_failed_title.clone(), body)
                        .with_retry(ScanRetry::Target(app_name)),
                );
            }
        }
        cx.notify();
    }

    pub(crate) fn submit_global_scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cleanup_leftover_review.is_none()
            && let Some(session) = self.leftover_cache.global.clone()
        {
            let scope = self.locale.strings().scan_global_scope.clone();
            self.show_cleanup_leftover_inline(
                scope,
                session,
                false,
                LeftoverRescan::Global,
                ReviewFreshness::CachedOrStale,
                cx,
            );
            return;
        }
        if self.tasks.active().is_some() {
            return;
        }
        self.modal = None;
        let title = self.locale.strings().scan_global_running_title.clone();
        let actions = self.actions.clone();
        self.spawn_scan_flow(
            title,
            false,
            cx,
            move |cancel, progress| actions.scan_global_leftovers(cancel, progress),
            move |view, result, cx| {
                view.finish_global_leftover_scan(result, cx);
            },
        );
        self.task_focus.focus(window, cx);
    }

    fn finish_global_leftover_scan(
        &mut self,
        result: Result<LeftoverPreviewSession, ScanActionError>,
        cx: &mut Context<Self>,
    ) {
        let strings = self.locale.strings();
        match result {
            Ok(session) => {
                self.store_leftover_session(&LeftoverRescan::Global, &session);
                let scope = strings.scan_global_scope.clone();
                if self.page == InventoryPage::Cleanup {
                    if session.preview().is_empty() {
                        self.detached_review
                            .take_if(|review| review.rescan.same_target(&LeftoverRescan::Global));
                        self.cleanup_leftover_review = None;
                        self.tasks.show_outcome(TaskOutcome::new(
                            NoticeTone::Info,
                            strings.leftover_empty_title.clone(),
                            strings.leftover_empty_body.clone(),
                        ));
                    } else {
                        self.show_cleanup_leftover_inline(
                            scope,
                            session,
                            false,
                            LeftoverRescan::Global,
                            ReviewFreshness::Fresh,
                            cx,
                        );
                    }
                } else {
                    self.surface_or_store_scan_result(
                        scope,
                        session,
                        false,
                        LeftoverRescan::Global,
                        cx,
                    );
                }
            }
            Err(ScanActionError::Cancelled(phase)) => {
                let phase = scan_phase_label(strings, phase);
                let body =
                    Strings::fill(&strings.scan_cancelled_dialog_notice, &[("phase", &phase)]);
                self.tasks.show_outcome(
                    TaskOutcome::new(
                        NoticeTone::Info,
                        strings.task_scan_cancelled_title.clone(),
                        body,
                    )
                    .with_retry(ScanRetry::Global),
                );
            }
            Err(ScanActionError::Failed(error)) => {
                let body = Strings::fill(&strings.scan_failed_body, &[("detail", &error)]);
                self.tasks.show_outcome(
                    TaskOutcome::new(NoticeTone::Warning, strings.scan_failed_title.clone(), body)
                        .with_retry(ScanRetry::Global),
                );
            }
        }
        cx.notify();
    }

    fn spawn_scan_flow<Scan, Finish>(
        &mut self,
        title: String,
        preserve_view: bool,
        cx: &mut Context<Self>,
        scan: Scan,
        finish: Finish,
    ) where
        Scan: FnOnce(
                &AtomicBool,
                &mut dyn FnMut(LeftoverScanProgress),
            ) -> Result<LeftoverPreviewSession, ScanActionError>
            + Send
            + 'static,
        Finish: FnOnce(&mut Self, Result<LeftoverPreviewSession, ScanActionError>, &mut Context<Self>)
            + 'static,
    {
        let stage = TaskStage::Scan(LeftoverScanProgress::default());
        let start = if preserve_view {
            self.tasks.start_preserving_view(title, stage)
        } else {
            self.tasks.start(title, stage)
        };
        let id = start.id;
        let cancel = start.cancel.clone();
        let (sender, receiver) = async_channel::unbounded::<ScanFlowEvent>();
        let background = cx.background_executor().spawn(async move {
            let result = scan(&cancel, &mut |progress| {
                let _ = sender.send_blocking(ScanFlowEvent::Progress(progress));
            });
            let _ = sender.send_blocking(ScanFlowEvent::Finished(result));
        });
        let mut finish = Some(finish);
        self._flow_task = Some(cx.spawn(async move |this, cx| {
            let _background = background;
            while let Ok(event) = receiver.recv().await {
                match event {
                    ScanFlowEvent::Progress(progress) => {
                        let _ =
                            this.update(cx, |view, cx| view.apply_scan_progress(id, progress, cx));
                    }
                    ScanFlowEvent::Finished(result) => {
                        let _ = this.update(cx, |view, cx| {
                            if view.tasks.finish(id)
                                && let Some(finish) = finish.take()
                            {
                                finish(view, result, cx);
                            }
                        });
                        break;
                    }
                }
            }
        }));
        cx.notify();
    }

    fn apply_scan_progress(
        &mut self,
        id: u64,
        progress: LeftoverScanProgress,
        cx: &mut Context<Self>,
    ) {
        if self.tasks.apply_progress(id, TaskStage::Scan(progress)) {
            cx.notify();
        }
    }

    fn cancel_active_scan(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.active() else {
            return;
        };
        if !matches!(
            task.stage(),
            TaskStage::Scan(_) | TaskStage::BrokenRefScan(_) | TaskStage::RuntimeAnalysis(_)
        ) {
            return;
        }
        let id = task.id();
        if self.tasks.request_cancel(id) {
            cx.notify();
        }
    }

    fn show_leftover_preview(
        &mut self,
        app_name: String,
        session: LeftoverPreviewSession,
        reboot_required: bool,
        rescan: LeftoverRescan,
        freshness: ReviewFreshness,
        cx: &mut Context<Self>,
    ) {
        self.tasks.dismiss_outcome();
        let view = self.review_entity(session, &rescan, cx);
        self.modal = Some(Modal::Leftovers {
            view,
            app_name,
            reboot_required,
            rescan,
            freshness,
            cleanup: CleanupState::Idle,
        });
    }

    fn show_cleanup_leftover_inline(
        &mut self,
        app_name: String,
        session: LeftoverPreviewSession,
        reboot_required: bool,
        rescan: LeftoverRescan,
        freshness: ReviewFreshness,
        cx: &mut Context<Self>,
    ) {
        if session.preview().is_empty() {
            self.cleanup_leftover_review = None;
            return;
        }
        let view = self.review_entity(session, &rescan, cx);
        self.modal = None;
        self.cleanup_leftover_review = Some(CleanupLeftoverReview {
            view,
            app_name,
            reboot_required,
            rescan,
            freshness,
            cleanup: CleanupState::Idle,
        });
        self.apply_cleanup_section(CleanupSection::Leftovers, cx);
        cx.notify();
    }

    fn restore_inline_cleanup_review(
        &mut self,
        view: Entity<LeftoverPreviewView>,
        app_name: String,
        reboot_required: bool,
        rescan: LeftoverRescan,
        freshness: ReviewFreshness,
        cleanup: CleanupState,
    ) -> bool {
        if self.page != InventoryPage::Cleanup {
            return false;
        }
        let view_id = view.entity_id();
        self.detached_review
            .take_if(|detached| detached.view.entity_id() == view_id);
        self.cleanup_leftover_review = Some(CleanupLeftoverReview {
            view,
            app_name,
            reboot_required,
            rescan,
            freshness,
            cleanup,
        });
        self.cleanup_leftover_origin_inline = false;
        self.cleanup_section = CleanupSection::Leftovers;
        self.cleanup_motion = None;
        true
    }

    fn review_entity(
        &mut self,
        session: LeftoverPreviewSession,
        rescan: &LeftoverRescan,
        cx: &mut Context<Self>,
    ) -> Entity<LeftoverPreviewView> {
        let locale = self.locale;
        match self
            .detached_review
            .take_if(|review| review.rescan.same_target(rescan))
        {
            Some(review) => {
                let previous = review.view.read(cx).session().clone();
                let mut refreshed = session;
                refreshed.preserve_selection_from(&previous);
                review.view.update(cx, |view, cx| {
                    view.replace_session(refreshed, cx);
                    view.set_locale(locale, cx);
                });
                review.view
            }
            None => {
                let owner = cx.entity().downgrade();
                let view = cx.new(|_| {
                    LeftoverPreviewView::from_session(session, locale)
                        .embedded()
                        .with_cleanup_owner(owner)
                });
                let subscription = cx.observe(&view, |_, _, cx| cx.notify());
                self._subscriptions.push(subscription);
                view
            }
        }
    }

    fn detach_review(
        &mut self,
        view: Entity<LeftoverPreviewView>,
        app_name: String,
        reboot_required: bool,
        rescan: LeftoverRescan,
        freshness: ReviewFreshness,
        cleanup: CleanupState,
        cx: &Context<Self>,
    ) {
        self.detached_review = Some(DetachedReview {
            view,
            app_name,
            reboot_required,
            rescan,
            freshness,
            detached_at: cx.background_executor().now(),
            cleanup,
        });
    }

    fn can_surface_review(&self) -> bool {
        self.modal.is_none() && self.tasks.is_expanded()
    }

    fn review_is_open(&self, view: &Entity<LeftoverPreviewView>) -> bool {
        let open = match &self.modal {
            Some(Modal::Leftovers { view, .. }) | Some(Modal::CleanupConfirm { view, .. }) => {
                Some(view)
            }
            _ => None,
        };
        open.is_some_and(|open| open.entity_id() == view.entity_id())
    }

    fn should_retain_review(
        view: &Entity<LeftoverPreviewView>,
        cleanup: &CleanupState,
        cx: &Context<Self>,
    ) -> bool {
        !view.read(cx).session().preview().is_empty() || !matches!(cleanup, CleanupState::Idle)
    }

    fn surface_or_store_scan_result(
        &mut self,
        app_name: String,
        session: LeftoverPreviewSession,
        reboot_required: bool,
        rescan: LeftoverRescan,
        cx: &mut Context<Self>,
    ) {
        if self.can_surface_review() {
            self.show_leftover_preview(
                app_name,
                session,
                reboot_required,
                rescan,
                ReviewFreshness::Fresh,
                cx,
            );
            return;
        }
        let strings = self.locale.strings();
        if session.preview().is_empty() {
            self.detached_review
                .take_if(|review| review.rescan.same_target(&rescan));
            let mut outcome = TaskOutcome::new(
                NoticeTone::Info,
                strings.leftover_empty_title.clone(),
                strings.leftover_empty_body.clone(),
            );
            if matches!(rescan, LeftoverRescan::AfterUninstall { .. })
                && let Some(receipt) = self.uninstall_receipt.clone()
            {
                outcome = outcome.with_receipt(receipt);
            }
            self.tasks.show_outcome(outcome);
            return;
        }
        let count = session.preview().counts().total().to_string();
        let view = self.review_entity(session, &rescan, cx);
        self.detach_review(
            view,
            app_name,
            reboot_required,
            rescan,
            ReviewFreshness::Fresh,
            CleanupState::Idle,
            cx,
        );
        self.tasks.show_outcome(
            TaskOutcome::new(
                NoticeTone::Success,
                strings.scan_complete_title.clone(),
                Strings::fill(&strings.scan_complete_body, &[("count", &count)]),
            )
            .with_review(),
        );
    }

    pub(crate) fn open_uninstall_dialog(
        &mut self,
        app: InstalledApp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tasks.active().is_some() {
            return;
        }
        if is_appx(&app) {
            self.open_appx_in_settings(&app.name, cx);
            return;
        }
        let mode = if supports_silent_uninstall(&app) {
            UninstallMode::Silent
        } else {
            UninstallMode::Interactive
        };
        self.open_uninstall_dialog_with_mode(app, mode, window, cx);
    }

    pub(crate) fn open_uninstall_dialog_with_mode(
        &mut self,
        app: InstalledApp,
        mode: UninstallMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tasks.active().is_some() {
            return;
        }
        if is_appx(&app) {
            self.open_appx_in_settings(&app.name, cx);
            return;
        }
        let plan = self.actions.plan_uninstall(&app, mode);
        self.modal = Some(Modal::UninstallConfirm {
            app: Box::new(app),
            mode,
            plan,
        });
        self.modal_focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn open_appx_in_settings_public(&mut self, cx: &mut Context<Self>) {
        self.open_appx_in_settings("Windows Settings", cx);
    }

    fn open_appx_in_settings(&mut self, app_name: &str, cx: &mut Context<Self>) {
        let app_name = app_name.to_string();
        let actions = self.actions.clone();
        let task = cx
            .background_executor()
            .spawn(async move { actions.open_appx_management() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            if let Err(detail) = result {
                let _ = this.update(cx, |view, cx| {
                    let strings = view.locale.strings();
                    let body = Strings::fill(
                        &strings.appx_manage_failed_body,
                        &[("app", &app_name), ("detail", &detail)],
                    );
                    view.tasks.show_outcome(TaskOutcome::new(
                        NoticeTone::Warning,
                        strings.appx_manage_failed_title.clone(),
                        body,
                    ));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Modal::Leftovers {
            view,
            app_name,
            reboot_required,
            rescan,
            freshness,
            cleanup,
        }) = self.modal.take()
        {
            if Self::should_retain_review(&view, &cleanup, cx) {
                self.detach_review(
                    view,
                    app_name,
                    reboot_required,
                    rescan,
                    freshness,
                    cleanup,
                    cx,
                );
            } else {
                self.detached_review
                    .take_if(|review| review.rescan.same_target(&rescan));
            }
        }
        self.focus_active_search(window, cx);
        cx.notify();
    }

    pub(crate) fn dismiss_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
            return;
        }
        let Some(modal) = self.modal.take() else {
            if self.tasks.outcome().is_some() && self.tasks.dismiss_outcome() {
                self.focus_active_search(window, cx);
                cx.notify();
                return;
            }
            if self.tasks.hide() {
                self.focus_active_search(window, cx);
                cx.notify();
            }
            return;
        };
        if matches!(modal, Modal::Busy { .. }) {
            self.modal = Some(modal);
            return;
        }
        self.modal = match modal {
            Modal::Leftovers {
                view,
                app_name,
                reboot_required,
                rescan,
                freshness,
                cleanup,
            } => {
                if Self::should_retain_review(&view, &cleanup, cx) {
                    self.detach_review(
                        view,
                        app_name,
                        reboot_required,
                        rescan,
                        freshness,
                        cleanup,
                        cx,
                    );
                } else {
                    self.detached_review
                        .take_if(|review| review.rescan.same_target(&rescan));
                }
                None
            }
            Modal::CleanupConfirm {
                view,
                app_name,
                reboot_required,
                rescan,
                freshness,
                ..
            } => {
                if self.cleanup_leftover_origin_inline
                    && self.restore_inline_cleanup_review(
                        view.clone(),
                        app_name.clone(),
                        reboot_required,
                        rescan.clone(),
                        freshness,
                        CleanupState::Idle,
                    )
                {
                    None
                } else {
                    Some(Modal::Leftovers {
                        view,
                        app_name,
                        reboot_required,
                        rescan,
                        freshness,
                        cleanup: CleanupState::Idle,
                    })
                }
            }
            Modal::RestoreConfirm {
                origin: RestoreOrigin::Backups,
                ..
            }
            | Modal::DeleteBackupConfirm { .. } => Some(Modal::Backups { error: None }),
            Modal::RestoreConfirm {
                origin: RestoreOrigin::History,
                ..
            } => None,
            _ => None,
        };
        if self.modal.is_some() {
            self.modal_focus.focus(window, cx);
        } else {
            self.focus_active_search(window, cx);
        }
        cx.notify();
    }

    fn uninstall_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some()
            || self.tasks.active().is_some()
            || self.page.category().is_none()
            || self.search.read(cx).focus_handle(cx).is_focused(window)
        {
            return;
        }
        let selected = {
            let table = self.table.read(cx);
            table
                .selected_row()
                .and_then(|row| table.delegate().app_at(row))
                .cloned()
        };
        if let Some(app) = selected {
            if !self.settings.confirm_delete_shortcut && !is_appx(&app) {
                let mode = UninstallMode::Interactive;
                let plan = self.actions.plan_uninstall(&app, mode);
                self.modal = Some(Modal::UninstallConfirm {
                    app: Box::new(app),
                    mode,
                    plan,
                });
                self.confirm_uninstall(window, cx);
            } else {
                self.open_uninstall_dialog(app, window, cx);
            }
        }
    }

    fn set_uninstall_mode(&mut self, mode: UninstallMode, cx: &mut Context<Self>) {
        let Some(app) = self.modal.as_ref().and_then(|modal| match modal {
            Modal::UninstallConfirm { app, .. } => Some(app.as_ref().clone()),
            _ => None,
        }) else {
            return;
        };
        let plan = self.actions.plan_uninstall(&app, mode);
        if let Some(Modal::UninstallConfirm {
            mode: current,
            plan: current_plan,
            ..
        }) = &mut self.modal
        {
            *current = mode;
            *current_plan = plan;
        }
        cx.notify();
    }

    fn confirm_uninstall(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::UninstallConfirm { app, plan, .. }) = self.modal.take() else {
            return;
        };
        self.uninstall_receipt = None;
        let strings = self.locale.strings();
        let plan = match plan {
            Ok(plan) => plan,
            Err(error) => {
                self.modal = Some(Modal::Notice {
                    tone: NoticeTone::Error,
                    title: strings.uninstall_result_title_error.clone(),
                    body: Strings::fill(&strings.uninstall_plan_error, &[("detail", &error)]),
                    show_backups: false,
                });
                cx.notify();
                return;
            }
        };
        let title = Strings::fill(&strings.uninstall_running_title, &[("app", &app.name)]);
        let start = self.tasks.start(
            title,
            TaskStage::Uninstall {
                stage: UninstallProgress::CapturingBaseline,
                pid: None,
            },
        );
        let id = start.id;
        let cancel = start.cancel.clone();
        let (sender, receiver) = async_channel::unbounded::<UninstallFlowEvent>();
        let actions = self.actions.clone();
        let timeout_secs = self.settings.uninstall_timeout_secs;
        let baseline_app = app.clone();
        let background = cx.background_executor().spawn(async move {
            let _ = sender.send_blocking(UninstallFlowEvent::Progress(
                UninstallProgress::CapturingBaseline,
            ));
            // Capture the baseline before the uninstaller can change the observed locations.
            let baseline = actions.capture_leftover_baseline(&baseline_app);
            let result = if cancel.load(Ordering::SeqCst) {
                Ok(UninstallResult::cancelled_before_start(&plan))
            } else {
                actions.execute_uninstall_with_timeout(
                    &plan,
                    u64::from(timeout_secs),
                    &cancel,
                    &mut |event| {
                        let _ = sender.send_blocking(UninstallFlowEvent::Progress(event));
                    },
                )
            };
            let receipt = result
                .as_ref()
                .ok()
                .map(|outcome| actions.verify_uninstall(&baseline_app, outcome));
            let _ = sender.send_blocking(UninstallFlowEvent::Finished {
                baseline: Box::new(baseline),
                result,
                receipt: Box::new(receipt),
            });
        });
        self._flow_task = Some(cx.spawn(async move |this, cx| {
            let _background = background;
            while let Ok(event) = receiver.recv().await {
                match event {
                    UninstallFlowEvent::Progress(progress) => {
                        let _ = this.update(cx, |view, cx| {
                            view.apply_uninstall_progress(id, progress, cx)
                        });
                    }
                    UninstallFlowEvent::Finished {
                        baseline,
                        result,
                        receipt,
                    } => {
                        let _ = this.update(cx, |view, cx| {
                            if view.tasks.finish(id) {
                                view.finish_uninstall(*app, *baseline, result, *receipt, cx);
                            }
                        });
                        break;
                    }
                }
            }
        }));
        self.task_focus.focus(window, cx);
        cx.notify();
    }

    fn apply_uninstall_progress(
        &mut self,
        id: u64,
        progress: UninstallProgress,
        cx: &mut Context<Self>,
    ) {
        if self.tasks.apply_uninstall_progress(id, progress) {
            cx.notify();
        }
    }

    fn cancel_uninstall(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.active() else {
            return;
        };
        if !matches!(task.stage(), TaskStage::Uninstall { .. }) {
            return;
        }
        let id = task.id();
        if self.tasks.request_cancel(id) {
            cx.notify();
        }
    }

    fn finish_uninstall(
        &mut self,
        app: InstalledApp,
        baseline: Option<LeftoverSnapshotSession>,
        result: Result<UninstallResult, String>,
        receipt: Option<UninstallReceipt>,
        cx: &mut Context<Self>,
    ) {
        let history_kind = match (&result, receipt.as_ref()) {
            (_, Some(receipt)) => Some(HistoryKind::Uninstall {
                app_id: app.id.clone(),
                app_name: app.name.clone(),
                receipt: Some(receipt.clone()),
                error: None,
                rechecked_at: None,
            }),
            (Err(error), None) => Some(HistoryKind::Uninstall {
                app_id: app.id.clone(),
                app_name: app.name.clone(),
                receipt: None,
                error: Some(error.clone()),
                rechecked_at: None,
            }),
            (Ok(_), None) => None,
        };
        self.clear_leftover_cache();
        self.reload(cx);
        self.uninstall_receipt = result.as_ref().ok().and(receipt);
        if let Some(kind) = history_kind {
            self.record_history(kind, cx);
        }
        match result {
            Ok(outcome)
                if matches!(
                    outcome.outcome,
                    ExitOutcome::Success | ExitOutcome::SuccessRebootRequired
                ) =>
            {
                if !self.settings.auto_scan_after_uninstall {
                    let strings = self.locale.strings();
                    let (tone, title, body) = uninstall_result_copy(&app.name, &outcome, strings);
                    let mut task_outcome = TaskOutcome::new(tone, title, body);
                    if let Some(receipt) = self.uninstall_receipt.clone() {
                        task_outcome = task_outcome.with_receipt(receipt);
                    }
                    self.tasks.show_outcome(task_outcome);
                    cx.notify();
                    return;
                }
                let reboot_required = outcome.outcome == ExitOutcome::SuccessRebootRequired;
                let strings = self.locale.strings();
                let title = Strings::fill(&strings.uninstall_scanning_title, &[("app", &app.name)]);
                let actions = self.actions.clone();
                let scan_app = app.clone();
                let scan_baseline = baseline.clone();
                let app_name = app.name.clone();
                let rescan = LeftoverRescan::AfterUninstall {
                    app: Arc::new(app),
                    baseline: baseline.map(Arc::new),
                };
                self.spawn_scan_flow(
                    title,
                    true,
                    cx,
                    move |cancel, progress| {
                        actions.scan_leftovers(&scan_app, scan_baseline.as_ref(), cancel, progress)
                    },
                    move |view, scan, cx| {
                        view.finish_leftover_scan(app_name, scan, reboot_required, rescan, cx);
                    },
                );
            }
            Ok(outcome) => {
                let strings = self.locale.strings();
                let (tone, title, body) = uninstall_result_copy(&app.name, &outcome, strings);
                let mut task_outcome = TaskOutcome::new(tone, title, body);
                if let Some(receipt) = self.uninstall_receipt.clone() {
                    task_outcome = task_outcome.with_receipt(receipt);
                }
                self.tasks.show_outcome(task_outcome);
            }
            Err(error) => {
                let strings = self.locale.strings();
                self.tasks.show_outcome(TaskOutcome::new(
                    NoticeTone::Error,
                    strings.uninstall_result_title_error.clone(),
                    error,
                ));
            }
        }
        cx.notify();
    }

    fn finish_leftover_scan(
        &mut self,
        app_name: String,
        scan: Result<LeftoverPreviewSession, ScanActionError>,
        reboot_required: bool,
        rescan: LeftoverRescan,
        cx: &mut Context<Self>,
    ) {
        let strings = self.locale.strings();
        match scan {
            Ok(session) => {
                if self.page == InventoryPage::Cleanup {
                    if session.preview().is_empty() {
                        self.cleanup_leftover_review = None;
                        self.cleanup_leftover_origin_inline = false;
                        self.tasks.show_outcome(TaskOutcome::new(
                            NoticeTone::Info,
                            strings.leftover_empty_title.clone(),
                            strings.leftover_empty_body.clone(),
                        ));
                    } else {
                        self.show_cleanup_leftover_inline(
                            app_name,
                            session,
                            reboot_required,
                            rescan,
                            ReviewFreshness::Fresh,
                            cx,
                        );
                    }
                } else {
                    self.surface_or_store_scan_result(
                        app_name,
                        session,
                        reboot_required,
                        rescan,
                        cx,
                    );
                }
            }
            Err(ScanActionError::Cancelled(phase)) => {
                let phase = scan_phase_label(strings, phase);
                let body = Strings::fill(
                    &strings.uninstall_scan_cancelled_body,
                    &[("app", &app_name), ("phase", &phase)],
                );
                self.tasks.show_outcome(TaskOutcome::new(
                    NoticeTone::Info,
                    strings.uninstall_scan_cancelled_title.clone(),
                    body,
                ));
            }
            Err(ScanActionError::Failed(error)) => {
                let body =
                    Strings::fill(&strings.uninstall_scan_failed_body, &[("detail", &error)]);
                self.tasks.show_outcome(TaskOutcome::new(
                    NoticeTone::Warning,
                    strings.uninstall_scan_failed_title.clone(),
                    body,
                ));
            }
        }
        cx.notify();
    }

    pub(crate) fn dismiss_cleanup_inline_review(&mut self, cx: &mut Context<Self>) {
        if self.tasks.active().is_some() {
            return;
        }
        let Some(review) = self.cleanup_leftover_review.take() else {
            return;
        };
        self.cleanup_leftover_origin_inline = false;
        if Self::should_retain_review(&review.view, &review.cleanup, cx) {
            self.detach_review(
                review.view,
                review.app_name,
                review.reboot_required,
                review.rescan,
                review.freshness,
                review.cleanup,
                cx,
            );
        } else {
            self.detached_review
                .take_if(|detached| detached.rescan.same_target(&review.rescan));
        }
        cx.notify();
    }

    pub(crate) fn request_inline_leftover_rescan(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tasks.active().is_some() {
            return;
        }
        let Some(review) = self.cleanup_leftover_review.take() else {
            return;
        };
        let CleanupLeftoverReview {
            view,
            app_name,
            reboot_required,
            rescan,
            freshness,
            cleanup,
        } = review;
        self.cleanup_leftover_origin_inline = self.page == InventoryPage::Cleanup;
        let previous = view.clone();
        self.detach_review(
            view,
            app_name.clone(),
            reboot_required,
            rescan.clone(),
            freshness,
            cleanup,
            cx,
        );
        let strings = self.locale.strings();
        let title = strings.leftover_refreshing_title.clone();
        let actions = self.actions.clone();
        let scan_rescan = rescan.clone();
        self.spawn_scan_flow(
            title,
            false,
            cx,
            move |cancel, progress| scan_for_rescan(actions, &scan_rescan, cancel, progress),
            move |view_state, result, cx| {
                view_state.finish_inline_leftover_rescan(
                    result,
                    previous,
                    app_name,
                    reboot_required,
                    rescan,
                    freshness,
                    cx,
                );
            },
        );
        self.task_focus.focus(window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_inline_leftover_rescan(
        &mut self,
        result: Result<LeftoverPreviewSession, ScanActionError>,
        previous: Entity<LeftoverPreviewView>,
        app_name: String,
        reboot_required: bool,
        rescan: LeftoverRescan,
        previous_freshness: ReviewFreshness,
        cx: &mut Context<Self>,
    ) {
        if !self.cleanup_leftover_origin_inline || self.page != InventoryPage::Cleanup {
            self.cleanup_leftover_origin_inline = false;
            self.finish_leftover_rescan(
                result,
                previous,
                app_name,
                reboot_required,
                rescan,
                previous_freshness,
                cx,
            );
            return;
        }
        let strings = self.locale.strings();
        match result {
            Ok(mut fresh) => {
                self.store_leftover_session(&rescan, &fresh);
                let previous_session = previous.read(cx).session().clone();
                fresh.preserve_selection_from(&previous_session);
                let nothing_left = fresh.preview().is_empty();
                previous.update(cx, |view, cx| view.replace_session(fresh, cx));
                if nothing_left {
                    self.detached_review
                        .take_if(|review| review.rescan.same_target(&rescan));
                    self.cleanup_leftover_review = None;
                    self.cleanup_leftover_origin_inline = false;
                    self.tasks.show_outcome(TaskOutcome::new(
                        NoticeTone::Info,
                        strings.leftover_empty_title.clone(),
                        strings.leftover_empty_body.clone(),
                    ));
                } else {
                    let restored = self.restore_inline_cleanup_review(
                        previous,
                        app_name,
                        reboot_required,
                        rescan,
                        ReviewFreshness::Fresh,
                        CleanupState::Idle,
                    );
                    debug_assert!(restored);
                    self.modal = None;
                }
            }
            Err(ScanActionError::Cancelled(phase)) => {
                let restored = self.restore_inline_cleanup_review(
                    previous,
                    app_name,
                    reboot_required,
                    rescan,
                    previous_freshness,
                    CleanupState::ScanCancelled(phase),
                );
                debug_assert!(restored);
                self.modal = None;
            }
            Err(ScanActionError::Failed(error)) => {
                let restored = self.restore_inline_cleanup_review(
                    previous,
                    app_name,
                    reboot_required,
                    rescan,
                    previous_freshness,
                    CleanupState::RefreshFailed(error),
                );
                debug_assert!(restored);
                self.modal = None;
            }
        }
        cx.notify();
    }

    fn request_leftover_rescan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.active().is_some() {
            return;
        }
        let Some(Modal::Leftovers {
            view,
            app_name,
            reboot_required,
            rescan,
            freshness,
            ..
        }) = self.modal.take()
        else {
            return;
        };
        let previous = view.clone();
        self.detach_review(
            view,
            app_name.clone(),
            reboot_required,
            rescan.clone(),
            freshness,
            CleanupState::Idle,
            cx,
        );
        let strings = self.locale.strings();
        let title = strings.leftover_refreshing_title.clone();
        let actions = self.actions.clone();
        let scan_rescan = rescan.clone();
        self.spawn_scan_flow(
            title,
            false,
            cx,
            move |cancel, progress| scan_for_rescan(actions, &scan_rescan, cancel, progress),
            move |view_state, result, cx| {
                view_state.finish_leftover_rescan(
                    result,
                    previous,
                    app_name,
                    reboot_required,
                    rescan,
                    freshness,
                    cx,
                );
            },
        );
        self.task_focus.focus(window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_leftover_rescan(
        &mut self,
        result: Result<LeftoverPreviewSession, ScanActionError>,
        previous: Entity<LeftoverPreviewView>,
        app_name: String,
        reboot_required: bool,
        rescan: LeftoverRescan,
        previous_freshness: ReviewFreshness,
        cx: &mut Context<Self>,
    ) {
        let strings = self.locale.strings();
        let surface = self.review_is_open(&previous) || self.can_surface_review();
        match result {
            Ok(mut fresh) => {
                self.store_leftover_session(&rescan, &fresh);
                let previous_session = previous.read(cx).session().clone();
                fresh.preserve_selection_from(&previous_session);
                let nothing_left = fresh.preview().is_empty();
                previous.update(cx, |view, cx| view.replace_session(fresh, cx));
                if surface {
                    self.modal = Some(Modal::Leftovers {
                        view: previous,
                        app_name,
                        reboot_required,
                        rescan,
                        freshness: ReviewFreshness::Fresh,
                        cleanup: CleanupState::Idle,
                    });
                } else if nothing_left {
                    self.detached_review
                        .take_if(|review| review.rescan.same_target(&rescan));
                    self.tasks.show_outcome(TaskOutcome::new(
                        NoticeTone::Info,
                        strings.leftover_empty_title.clone(),
                        strings.leftover_empty_body.clone(),
                    ));
                } else {
                    self.detach_review(
                        previous,
                        app_name,
                        reboot_required,
                        rescan,
                        ReviewFreshness::Fresh,
                        CleanupState::Idle,
                        cx,
                    );
                    self.tasks.show_outcome(
                        TaskOutcome::new(
                            NoticeTone::Success,
                            strings.leftover_refresh_done_title.clone(),
                            strings.leftover_refresh_done_body.clone(),
                        )
                        .with_review(),
                    );
                }
            }
            Err(ScanActionError::Cancelled(phase)) => {
                let cleanup = CleanupState::ScanCancelled(phase);
                let phase = scan_phase_label(strings, phase);
                let body =
                    Strings::fill(&strings.scan_cancelled_previous_alert, &[("phase", &phase)]);
                if surface {
                    self.modal = Some(Modal::Leftovers {
                        view: previous,
                        app_name,
                        reboot_required,
                        rescan,
                        freshness: previous_freshness,
                        cleanup,
                    });
                } else {
                    self.detach_review(
                        previous,
                        app_name,
                        reboot_required,
                        rescan,
                        previous_freshness,
                        cleanup,
                        cx,
                    );
                    self.tasks.show_outcome(
                        TaskOutcome::new(
                            NoticeTone::Info,
                            strings.task_scan_cancelled_title.clone(),
                            body,
                        )
                        .with_review(),
                    );
                }
            }
            Err(ScanActionError::Failed(error)) => {
                let cleanup = CleanupState::RefreshFailed(error.clone());
                let body = Strings::fill(
                    &strings.leftover_refresh_failed_alert,
                    &[("detail", &error)],
                );
                if surface {
                    self.modal = Some(Modal::Leftovers {
                        view: previous,
                        app_name,
                        reboot_required,
                        rescan,
                        freshness: previous_freshness,
                        cleanup,
                    });
                } else {
                    self.detach_review(
                        previous,
                        app_name,
                        reboot_required,
                        rescan,
                        previous_freshness,
                        cleanup,
                        cx,
                    );
                    self.tasks.show_outcome(
                        TaskOutcome::new(
                            NoticeTone::Warning,
                            strings.scan_failed_title.clone(),
                            body,
                        )
                        .with_review(),
                    );
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn request_leftover_cleanup_for(
        &mut self,
        view: Entity<LeftoverPreviewView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tasks.active().is_some() {
            return;
        }
        let from_inline = self
            .cleanup_leftover_review
            .as_ref()
            .is_some_and(|review| review.view.entity_id() == view.entity_id());
        let metadata = self
            .cleanup_leftover_review
            .as_ref()
            .filter(|_| from_inline)
            .map(|review| {
                (
                    review.app_name.clone(),
                    review.reboot_required,
                    review.rescan.clone(),
                    review.freshness,
                )
            })
            .or_else(|| match &self.modal {
                Some(Modal::Leftovers {
                    view: open,
                    app_name,
                    reboot_required,
                    rescan,
                    freshness,
                    ..
                }) if open.entity_id() == view.entity_id() => Some((
                    app_name.clone(),
                    *reboot_required,
                    rescan.clone(),
                    *freshness,
                )),
                _ => None,
            });
        let Some((app_name, reboot_required, rescan, freshness)) = metadata else {
            return;
        };
        self.cleanup_leftover_origin_inline = from_inline;
        self.cleanup_leftover_review = None;
        self.modal = Some(Modal::Leftovers {
            view,
            app_name,
            reboot_required,
            rescan,
            freshness,
            cleanup: CleanupState::Idle,
        });
        self.request_cleanup(window, cx);
    }

    fn request_cleanup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.active().is_some() {
            return;
        }
        let Some(Modal::Leftovers {
            view,
            app_name,
            reboot_required,
            rescan,
            freshness,
            ..
        }) = self.modal.take()
        else {
            return;
        };
        if view.read(cx).session().summary().selected_count == 0 {
            self.modal = Some(Modal::Leftovers {
                view,
                app_name,
                reboot_required,
                rescan,
                freshness,
                cleanup: CleanupState::Idle,
            });
            return;
        }
        if freshness == ReviewFreshness::Fresh {
            let mode = self.default_cleanup_mode();
            self.modal = Some(Modal::CleanupConfirm {
                view,
                app_name,
                reboot_required,
                rescan,
                freshness,
                mode,
            });
            self.modal_focus.focus(window, cx);
            cx.notify();
            return;
        }
        let session = view.read(cx).session().clone();
        let view = view.clone();
        self.detach_review(
            view.clone(),
            app_name.clone(),
            reboot_required,
            rescan.clone(),
            ReviewFreshness::CachedOrStale,
            CleanupState::Idle,
            cx,
        );
        let strings = self.locale.strings();
        let title = strings.leftover_rescan_title.clone();
        let actions = self.actions.clone();
        self.spawn_scan_flow(
            title,
            false,
            cx,
            move |cancel, progress| actions.verify_selected_leftovers(&session, cancel, progress),
            move |view_state, result, cx| {
                view_state.finish_cleanup_rescan(
                    result,
                    view,
                    app_name,
                    reboot_required,
                    rescan,
                    cx,
                );
            },
        );
        self.task_focus.focus(window, cx);
    }

    fn finish_cleanup_rescan(
        &mut self,
        result: Result<LeftoverPreviewSession, ScanActionError>,
        previous: Entity<LeftoverPreviewView>,
        app_name: String,
        reboot_required: bool,
        rescan: LeftoverRescan,
        cx: &mut Context<Self>,
    ) {
        let strings = self.locale.strings();
        let surface = self.review_is_open(&previous) || self.can_surface_review();
        let origin_inline = self.cleanup_leftover_origin_inline;
        match result {
            Ok(mut fresh) => {
                self.store_leftover_session(&rescan, &fresh);
                let previous_session = previous.read(cx).session().clone();
                fresh.preserve_selection_from(&previous_session);
                let counts = fresh.preview().counts();
                let nothing_left = counts.total() == 0;
                let selected_count = fresh.summary().selected_count;
                // Keep CachedOrStale if unverified unselected items remain so
                // backing out and picking another cached item still verifies it.
                let next_freshness = if selected_count >= counts.total() {
                    ReviewFreshness::Fresh
                } else {
                    ReviewFreshness::CachedOrStale
                };
                previous.update(cx, |view, cx| view.replace_session(fresh, cx));
                if nothing_left {
                    self.detached_review = None;
                    self.cleanup_leftover_review = None;
                    self.cleanup_leftover_origin_inline = false;
                    self.tasks.show_outcome(TaskOutcome::new(
                        NoticeTone::Info,
                        strings.leftover_cleanup_nothing_title.clone(),
                        strings.leftover_cleanup_nothing_body.clone(),
                    ));
                } else if selected_count > 0 && (origin_inline || surface) {
                    let mode = self.default_cleanup_mode();
                    self.modal = Some(Modal::CleanupConfirm {
                        view: previous,
                        app_name,
                        reboot_required,
                        rescan,
                        freshness: next_freshness,
                        mode,
                    });
                } else if origin_inline && self.page == InventoryPage::Cleanup {
                    let restored = self.restore_inline_cleanup_review(
                        previous,
                        app_name,
                        reboot_required,
                        rescan,
                        next_freshness,
                        CleanupState::Idle,
                    );
                    debug_assert!(restored);
                    self.modal = None;
                } else if surface {
                    self.modal = Some(Modal::Leftovers {
                        view: previous,
                        app_name,
                        reboot_required,
                        rescan,
                        freshness: next_freshness,
                        cleanup: CleanupState::Idle,
                    });
                } else {
                    let restored = origin_inline
                        && self.restore_inline_cleanup_review(
                            previous.clone(),
                            app_name.clone(),
                            reboot_required,
                            rescan.clone(),
                            next_freshness,
                            CleanupState::Idle,
                        );
                    if !restored {
                        self.cleanup_leftover_origin_inline = false;
                        self.detach_review(
                            previous,
                            app_name,
                            reboot_required,
                            rescan,
                            next_freshness,
                            CleanupState::Idle,
                            cx,
                        );
                    }
                    if selected_count == 0 {
                        self.tasks.show_outcome(
                            TaskOutcome::new(
                                NoticeTone::Success,
                                strings.leftover_refresh_done_title.clone(),
                                strings.leftover_refresh_done_body.clone(),
                            )
                            .with_review(),
                        );
                    } else {
                        self.tasks.show_outcome(
                            TaskOutcome::new(
                                NoticeTone::Success,
                                strings.leftover_cleanup_confirm_title.clone(),
                                strings.leftover_refresh_done_body.clone(),
                            )
                            .with_continue_cleanup(),
                        );
                    }
                }
            }
            Err(ScanActionError::Cancelled(phase)) => {
                let cleanup = CleanupState::ScanCancelled(phase);
                let phase = scan_phase_label(strings, phase);
                let body =
                    Strings::fill(&strings.scan_cancelled_previous_alert, &[("phase", &phase)]);
                if origin_inline
                    && self.restore_inline_cleanup_review(
                        previous.clone(),
                        app_name.clone(),
                        reboot_required,
                        rescan.clone(),
                        ReviewFreshness::CachedOrStale,
                        cleanup.clone(),
                    )
                {
                    self.modal = None;
                } else if surface {
                    self.modal = Some(Modal::Leftovers {
                        view: previous,
                        app_name,
                        reboot_required,
                        rescan,
                        freshness: ReviewFreshness::CachedOrStale,
                        cleanup,
                    });
                } else {
                    self.detach_review(
                        previous,
                        app_name,
                        reboot_required,
                        rescan,
                        ReviewFreshness::CachedOrStale,
                        cleanup,
                        cx,
                    );
                    self.tasks.show_outcome(
                        TaskOutcome::new(
                            NoticeTone::Info,
                            strings.task_scan_cancelled_title.clone(),
                            body,
                        )
                        .with_review(),
                    );
                }
            }
            Err(ScanActionError::Failed(error)) => {
                let cleanup = CleanupState::RescanFailed(error.clone());
                let body =
                    Strings::fill(&strings.leftover_rescan_failed_alert, &[("detail", &error)]);
                if origin_inline
                    && self.restore_inline_cleanup_review(
                        previous.clone(),
                        app_name.clone(),
                        reboot_required,
                        rescan.clone(),
                        ReviewFreshness::CachedOrStale,
                        cleanup.clone(),
                    )
                {
                    self.modal = None;
                } else if surface {
                    self.modal = Some(Modal::Leftovers {
                        view: previous,
                        app_name,
                        reboot_required,
                        rescan,
                        freshness: ReviewFreshness::CachedOrStale,
                        cleanup,
                    });
                } else {
                    self.detach_review(
                        previous,
                        app_name,
                        reboot_required,
                        rescan,
                        ReviewFreshness::CachedOrStale,
                        cleanup,
                        cx,
                    );
                    self.tasks.show_outcome(
                        TaskOutcome::new(
                            NoticeTone::Warning,
                            strings.leftover_rescan_failed_title.clone(),
                            body,
                        )
                        .with_review(),
                    );
                }
            }
        }
        cx.notify();
    }

    fn cancel_cleanup(&mut self, cx: &mut Context<Self>) {
        let Some(Modal::CleanupConfirm {
            view,
            app_name,
            reboot_required,
            rescan,
            freshness,
            ..
        }) = self.modal.take()
        else {
            return;
        };
        if self.cleanup_leftover_origin_inline
            && self.restore_inline_cleanup_review(
                view.clone(),
                app_name.clone(),
                reboot_required,
                rescan.clone(),
                freshness,
                CleanupState::Idle,
            )
        {
            self.modal = None;
        } else {
            self.modal = Some(Modal::Leftovers {
                view,
                app_name,
                reboot_required,
                rescan,
                freshness,
                cleanup: CleanupState::Idle,
            });
        }
        cx.notify();
    }

    fn set_cleanup_mode(&mut self, backup: bool, cx: &mut Context<Self>) {
        let mode = if backup {
            CleanupMode::Backup
        } else {
            CleanupMode::Permanent
        };
        match &mut self.modal {
            Some(Modal::CleanupConfirm { mode: current, .. })
            | Some(Modal::SlimConfirm { mode: current, .. }) => {
                *current = mode;
                cx.notify();
            }
            _ => {}
        }
    }

    fn confirm_cleanup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::CleanupConfirm {
            view,
            app_name,
            reboot_required,
            mode,
            rescan,
            freshness,
        }) = self.modal.take()
        else {
            return;
        };
        let session = view.read(cx).session().clone();
        if session.summary().selected_count == 0 {
            self.modal = Some(Modal::Leftovers {
                view,
                app_name,
                reboot_required,
                rescan,
                freshness,
                cleanup: CleanupState::Idle,
            });
            cx.notify();
            return;
        }
        let leftovers = view.clone();
        let title = if mode == CleanupMode::Permanent {
            self.locale
                .strings()
                .leftover_cleaning_permanent_title
                .clone()
        } else {
            self.locale.strings().leftover_cleaning_title.clone()
        };
        self.spawn_cleanup_job(window, cx, session, mode, title, move |view, result, cx| {
            view.finish_cleanup(
                leftovers.clone(),
                app_name.clone(),
                reboot_required,
                rescan.clone(),
                result,
                cx,
            );
        });
    }

    fn cancel_slim_cleanup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.modal, Some(Modal::SlimConfirm { .. })) {
            self.modal = None;
            self.focus_active_search(window, cx);
            cx.notify();
        }
    }

    fn confirm_slim_cleanup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::SlimConfirm {
            app_name,
            plan,
            mode,
        }) = self.modal.take()
        else {
            return;
        };
        let session = unis_app::slimming_session(&plan);
        if session.summary().selected_count == 0 {
            self.modal = None;
            self.focus_active_search(window, cx);
            cx.notify();
            return;
        }
        let strings = self.locale.strings();
        let title = if mode == CleanupMode::Permanent {
            strings.details_slim_cleaning_permanent_title.clone()
        } else {
            strings.details_slim_cleaning_title.clone()
        };
        self.spawn_cleanup_job(window, cx, session, mode, title, move |view, result, cx| {
            view.finish_slim_cleanup(&app_name, result, cx);
        });
    }

    fn spawn_cleanup_job(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        session: LeftoverPreviewSession,
        mode: CleanupMode,
        title: String,
        finish: impl Fn(&mut Self, Result<CleanupOutcome, String>, &mut Context<Self>) + 'static,
    ) {
        let start = self.tasks.start(
            title,
            TaskStage::Cleanup {
                progress: CleanupProgress {
                    phase: CleanupPhase::CheckingOccupancy,
                    completed_targets: 0,
                    total_targets: session.summary().selected_count,
                },
                mode,
            },
        );
        let id = start.id;
        let cancel = start.cancel.clone();
        let (sender, receiver) = async_channel::unbounded::<CleanupFlowEvent>();
        let actions = self.actions.clone();
        let background = cx.background_executor().spawn(async move {
            let result = actions.clean_leftovers(&session, mode, &cancel, &mut |progress| {
                let _ = sender.send_blocking(CleanupFlowEvent::Progress(progress));
            });
            let _ = sender.send_blocking(CleanupFlowEvent::Finished(result));
        });
        self._flow_task = Some(cx.spawn(async move |this, cx| {
            let _background = background;
            while let Ok(event) = receiver.recv().await {
                match event {
                    CleanupFlowEvent::Progress(progress) => {
                        let _ = this
                            .update(cx, |view, cx| view.apply_cleanup_progress(id, progress, cx));
                    }
                    CleanupFlowEvent::Finished(result) => {
                        let _ = this.update(cx, |view, cx| {
                            if view.tasks.finish(id) {
                                finish(view, result, cx);
                            }
                        });
                        break;
                    }
                }
            }
        }));
        self.task_focus.focus(window, cx);
        cx.notify();
    }

    fn finish_slim_cleanup(
        &mut self,
        app_name: &str,
        result: Result<CleanupOutcome, String>,
        cx: &mut Context<Self>,
    ) {
        let strings = self.locale.strings();
        let history_kind = cleanup_history_kind(app_name, &result);
        match result {
            Ok(CleanupOutcome::Completed {
                manifest,
                skipped_targets,
                blocked_targets,
            }) => {
                self.clear_leftover_cache();
                self.reload(cx);
                self.refresh_backups(cx);
                let count = manifest.entries.len().to_string();
                let size = format_size_bytes(manifest.total_size_bytes());
                let skipped = skipped_targets.to_string();
                let mut values = vec![
                    ("backup", manifest.id.as_str()),
                    ("count", count.as_str()),
                    ("size", size.as_str()),
                ];
                if !blocked_targets.is_empty() {
                    let blocked = blocked_targets.len().to_string();
                    values.push(("blocked", blocked.as_str()));
                    let template = if skipped_targets == 0 {
                        &strings.details_slim_partial_body
                    } else {
                        values.push(("skipped", skipped.as_str()));
                        &strings.details_slim_partial_body_vanished
                    };
                    self.tasks.show_outcome(
                        TaskOutcome::new(
                            NoticeTone::Warning,
                            strings.details_slim_partial_title.clone(),
                            Strings::fill(template, &values),
                        )
                        .with_backups(),
                    );
                } else {
                    let template = if skipped_targets == 0 {
                        &strings.details_slim_done_body
                    } else {
                        values.push(("skipped", skipped.as_str()));
                        &strings.details_slim_done_body_skipped
                    };
                    let outcome = TaskOutcome::new(
                        NoticeTone::Success,
                        strings.details_slim_done_title.clone(),
                        Strings::fill(template, &values),
                    )
                    .with_backups();
                    self.tasks.show_outcome(outcome);
                }
            }
            Ok(CleanupOutcome::Deleted {
                deleted_targets,
                skipped_targets,
                blocked_targets,
            }) => {
                self.clear_leftover_cache();
                self.reload(cx);
                let count = deleted_targets.to_string();
                let skipped = skipped_targets.to_string();
                let mut values = vec![("count", count.as_str())];
                if !blocked_targets.is_empty() {
                    let blocked = blocked_targets.len().to_string();
                    values.push(("blocked", blocked.as_str()));
                    let template = if skipped_targets == 0 {
                        &strings.details_slim_partial_body
                    } else {
                        values.push(("skipped", skipped.as_str()));
                        &strings.details_slim_partial_body_vanished
                    };
                    self.tasks.show_outcome(TaskOutcome::new(
                        NoticeTone::Warning,
                        strings.details_slim_partial_title.clone(),
                        Strings::fill(template, &values),
                    ));
                } else {
                    let template = if skipped_targets == 0 {
                        &strings.details_slim_permanent_done_body
                    } else {
                        values.push(("skipped", skipped.as_str()));
                        &strings.details_slim_permanent_done_body_skipped
                    };
                    let outcome = TaskOutcome::new(
                        NoticeTone::Success,
                        strings.details_slim_permanent_done_title.clone(),
                        Strings::fill(template, &values),
                    );
                    self.tasks.show_outcome(outcome);
                }
            }
            Ok(CleanupOutcome::Blocked { blocked_targets }) => {
                let count = blocked_targets.len().to_string();
                self.tasks.show_outcome(TaskOutcome::new(
                    NoticeTone::Warning,
                    strings.details_slim_blocked_title.clone(),
                    Strings::fill(
                        &strings.details_slim_blocked_body,
                        &[("count", count.as_str())],
                    ),
                ));
            }
            Ok(CleanupOutcome::NothingToDo) => {
                self.clear_leftover_cache();
                self.tasks.show_outcome(TaskOutcome::new(
                    NoticeTone::Info,
                    strings.details_slim_nothing_title.clone(),
                    strings.details_slim_nothing_body.clone(),
                ));
            }
            Ok(CleanupOutcome::Cancelled(cancellation)) => {
                let tone =
                    if cancellation.mode == CleanupMode::Permanent || !cancellation.rolled_back {
                        NoticeTone::Warning
                    } else {
                        NoticeTone::Info
                    };
                self.tasks.show_outcome(TaskOutcome::new(
                    tone,
                    strings.leftover_cleanup_cancelled_title.clone(),
                    cleanup_cancelled_message(&cancellation, strings),
                ));
            }
            Err(error) => {
                let body = Strings::fill(&strings.details_slim_error, &[("detail", &error)]);
                self.tasks.show_outcome(TaskOutcome::new(
                    NoticeTone::Error,
                    strings.details_slim_failed_title.clone(),
                    body,
                ));
            }
        }
        if let Some(kind) = history_kind {
            self.record_history(kind, cx);
        }
        cx.notify();
    }

    fn apply_cleanup_progress(
        &mut self,
        id: u64,
        progress: CleanupProgress,
        cx: &mut Context<Self>,
    ) {
        if self.tasks.apply_cleanup_progress(id, progress) {
            cx.notify();
        }
    }

    fn cancel_active_cleanup(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.active() else {
            return;
        };
        if !matches!(task.stage(), TaskStage::Cleanup { .. }) {
            return;
        }
        let id = task.id();
        if self.tasks.request_cancel(id) {
            cx.notify();
        }
    }

    fn update_review_after_occupancy_skip(
        &mut self,
        leftovers: &Entity<LeftoverPreviewView>,
        blocked: &[TargetOccupancy],
        remove_cleaned: bool,
        cx: &mut Context<Self>,
    ) {
        let blocked_keys: BTreeSet<String> =
            blocked.iter().map(|item| item.target.sort_key()).collect();
        leftovers.update(cx, |view, cx| {
            if remove_cleaned {
                let session = view.session().clone();
                let removed: BTreeSet<String> = session
                    .selected_targets()
                    .iter()
                    .map(LeftoverTarget::sort_key)
                    .filter(|key| !blocked_keys.contains(key))
                    .collect();
                if !removed.is_empty() {
                    let remaining = session.without_targets(&removed);
                    view.replace_session(remaining, cx);
                }
            }
            view.set_occupancy(blocked, cx);
        });
    }

    fn restore_review_after_incomplete_cleanup(
        &mut self,
        leftovers: Entity<LeftoverPreviewView>,
        app_name: String,
        reboot_required: bool,
        rescan: LeftoverRescan,
        cleanup: CleanupState,
        cx: &mut Context<Self>,
    ) {
        let restored = self.cleanup_leftover_origin_inline
            && self.restore_inline_cleanup_review(
                leftovers.clone(),
                app_name.clone(),
                reboot_required,
                rescan.clone(),
                ReviewFreshness::CachedOrStale,
                cleanup.clone(),
            );
        if !restored {
            self.cleanup_leftover_origin_inline = false;
            self.detach_review(
                leftovers,
                app_name,
                reboot_required,
                rescan,
                ReviewFreshness::CachedOrStale,
                cleanup,
                cx,
            );
        }
    }

    fn finish_cleanup(
        &mut self,
        leftovers: Entity<LeftoverPreviewView>,
        app_name: String,
        reboot_required: bool,
        rescan: LeftoverRescan,
        result: Result<CleanupOutcome, String>,
        cx: &mut Context<Self>,
    ) {
        let strings = self.locale.strings();
        let mut receipt = self.uninstall_receipt.clone();
        let history_kind = cleanup_history_kind(&app_name, &result);
        match result {
            Ok(CleanupOutcome::Completed {
                manifest,
                skipped_targets,
                blocked_targets,
            }) => {
                let count = manifest.entries.len().to_string();
                let size = format_size_bytes(manifest.total_size_bytes());
                let skipped = skipped_targets.to_string();
                let mut values = vec![
                    ("backup", manifest.id.as_str()),
                    ("count", count.as_str()),
                    ("size", size.as_str()),
                ];
                let mut outcome = if blocked_targets.is_empty() {
                    self.clear_leftover_cache();
                    self.detached_review = None;
                    self.reload(cx);
                    self.refresh_backups(cx);
                    let template = if skipped_targets == 0 {
                        &strings.leftover_cleanup_done_body
                    } else {
                        values.push(("skipped", skipped.as_str()));
                        &strings.leftover_cleanup_done_body_skipped
                    };
                    let body = Strings::fill(template, &values);
                    TaskOutcome::new(
                        NoticeTone::Success,
                        strings.leftover_cleanup_done_title.clone(),
                        body,
                    )
                    .with_backups()
                } else {
                    self.leftover_cache = LeftoverScanCache::default();
                    self.reload(cx);
                    self.refresh_backups(cx);
                    self.update_review_after_occupancy_skip(&leftovers, &blocked_targets, true, cx);
                    self.restore_review_after_incomplete_cleanup(
                        leftovers,
                        app_name,
                        reboot_required,
                        rescan,
                        CleanupState::Idle,
                        cx,
                    );
                    let blocked = blocked_targets.len().to_string();
                    values.push(("blocked", blocked.as_str()));
                    let template = if skipped_targets == 0 {
                        &strings.leftover_cleanup_partial_body
                    } else {
                        values.push(("skipped", skipped.as_str()));
                        &strings.leftover_cleanup_partial_body_vanished
                    };
                    let body = Strings::fill(template, &values);
                    TaskOutcome::new(
                        NoticeTone::Warning,
                        strings.leftover_cleanup_partial_title.clone(),
                        body,
                    )
                    .with_backups()
                    .with_review()
                };
                if let Some(receipt) = &mut receipt {
                    receipt.record_backup_cleanup(
                        manifest.id.clone(),
                        manifest.entries.len(),
                        skipped_targets + blocked_targets.len(),
                    );
                    self.uninstall_receipt = Some(receipt.clone());
                }
                if let Some(receipt) = receipt {
                    outcome = outcome.with_receipt(receipt);
                }
                self.tasks.show_outcome(outcome);
            }
            Ok(CleanupOutcome::Deleted {
                deleted_targets,
                skipped_targets,
                blocked_targets,
            }) => {
                let count = deleted_targets.to_string();
                let skipped = skipped_targets.to_string();
                let mut values = vec![("count", count.as_str())];
                let mut outcome = if blocked_targets.is_empty() {
                    self.clear_leftover_cache();
                    self.detached_review = None;
                    self.reload(cx);
                    let template = if skipped_targets == 0 {
                        &strings.leftover_permanent_cleanup_done_body
                    } else {
                        values.push(("skipped", skipped.as_str()));
                        &strings.leftover_permanent_cleanup_done_body_skipped
                    };
                    let body = Strings::fill(template, &values);
                    TaskOutcome::new(
                        NoticeTone::Success,
                        strings.leftover_permanent_cleanup_done_title.clone(),
                        body,
                    )
                } else {
                    self.leftover_cache = LeftoverScanCache::default();
                    self.reload(cx);
                    self.update_review_after_occupancy_skip(&leftovers, &blocked_targets, true, cx);
                    self.restore_review_after_incomplete_cleanup(
                        leftovers,
                        app_name,
                        reboot_required,
                        rescan,
                        CleanupState::Idle,
                        cx,
                    );
                    let blocked = blocked_targets.len().to_string();
                    values.push(("blocked", blocked.as_str()));
                    let template = if skipped_targets == 0 {
                        &strings.leftover_permanent_partial_body
                    } else {
                        values.push(("skipped", skipped.as_str()));
                        &strings.leftover_permanent_partial_body_vanished
                    };
                    let body = Strings::fill(template, &values);
                    TaskOutcome::new(
                        NoticeTone::Warning,
                        strings.leftover_permanent_partial_title.clone(),
                        body,
                    )
                    .with_review()
                };
                if let Some(receipt) = &mut receipt {
                    receipt.record_permanent_cleanup(
                        deleted_targets,
                        skipped_targets + blocked_targets.len(),
                    );
                    self.uninstall_receipt = Some(receipt.clone());
                }
                if let Some(receipt) = receipt {
                    outcome = outcome.with_receipt(receipt);
                }
                self.tasks.show_outcome(outcome);
            }
            Ok(CleanupOutcome::Blocked { blocked_targets }) => {
                self.update_review_after_occupancy_skip(&leftovers, &blocked_targets, false, cx);
                self.restore_review_after_incomplete_cleanup(
                    leftovers,
                    app_name,
                    reboot_required,
                    rescan,
                    CleanupState::Idle,
                    cx,
                );
                let count = blocked_targets.len().to_string();
                let body = Strings::fill(
                    &strings.leftover_cleanup_blocked_body,
                    &[("count", count.as_str())],
                );
                let mut outcome = TaskOutcome::new(
                    NoticeTone::Warning,
                    strings.leftover_cleanup_blocked_title.clone(),
                    body,
                )
                .with_review();
                if let Some(receipt) = receipt {
                    outcome = outcome.with_receipt(receipt);
                }
                self.tasks.show_outcome(outcome);
            }
            Ok(CleanupOutcome::NothingToDo) => {
                self.clear_leftover_cache();
                self.detached_review = None;
                let mut outcome = TaskOutcome::new(
                    NoticeTone::Info,
                    strings.leftover_cleanup_nothing_title.clone(),
                    strings.leftover_cleanup_nothing_body.clone(),
                );
                if let Some(receipt) = receipt {
                    outcome = outcome.with_receipt(receipt);
                }
                self.tasks.show_outcome(outcome);
            }
            Ok(CleanupOutcome::Cancelled(cancellation)) => {
                let cleanup = CleanupState::Cancelled(cancellation);
                let restored = self.cleanup_leftover_origin_inline
                    && self.restore_inline_cleanup_review(
                        leftovers.clone(),
                        app_name.clone(),
                        reboot_required,
                        rescan.clone(),
                        ReviewFreshness::CachedOrStale,
                        cleanup.clone(),
                    );
                if !restored {
                    self.cleanup_leftover_origin_inline = false;
                    self.detach_review(
                        leftovers,
                        app_name,
                        reboot_required,
                        rescan,
                        ReviewFreshness::CachedOrStale,
                        cleanup,
                        cx,
                    );
                }
                let tone =
                    if cancellation.mode == CleanupMode::Permanent || !cancellation.rolled_back {
                        NoticeTone::Warning
                    } else {
                        NoticeTone::Info
                    };
                if let Some(receipt) = &mut receipt
                    && cancellation.mode == CleanupMode::Permanent
                {
                    receipt.record_permanent_cleanup(cancellation.completed_targets, 0);
                    self.uninstall_receipt = Some(receipt.clone());
                }
                let mut outcome = TaskOutcome::new(
                    tone,
                    strings.leftover_cleanup_cancelled_title.clone(),
                    cleanup_cancelled_message(&cancellation, strings),
                )
                .with_review();
                if let Some(receipt) = receipt {
                    outcome = outcome.with_receipt(receipt);
                }
                self.tasks.show_outcome(outcome);
            }
            Err(error) => {
                let body = leftover_cleanup_failure_text(&error, strings);
                let restored = self.cleanup_leftover_origin_inline
                    && self.restore_inline_cleanup_review(
                        leftovers.clone(),
                        app_name.clone(),
                        reboot_required,
                        rescan.clone(),
                        ReviewFreshness::CachedOrStale,
                        CleanupState::Failed(error.clone()),
                    );
                if !restored {
                    self.cleanup_leftover_origin_inline = false;
                    self.detach_review(
                        leftovers,
                        app_name,
                        reboot_required,
                        rescan,
                        ReviewFreshness::CachedOrStale,
                        CleanupState::Failed(error),
                        cx,
                    );
                }
                let mut outcome = TaskOutcome::new(
                    NoticeTone::Error,
                    strings.leftover_cleanup_failed_title.clone(),
                    body,
                )
                .with_review();
                if let Some(receipt) = receipt {
                    outcome = outcome.with_receipt(receipt);
                }
                self.tasks.show_outcome(outcome);
            }
        }
        if let Some(kind) = history_kind {
            self.record_history(kind, cx);
        }
        cx.notify();
    }

    fn open_backups(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.active().is_none() {
            self.tasks.dismiss_outcome();
        }
        self.modal = Some(Modal::Backups { error: None });
        self.modal_focus.focus(window, cx);
        self.refresh_backups(cx);
    }

    fn back_to_backups(&mut self, cx: &mut Context<Self>) {
        self.modal = Some(Modal::Backups { error: None });
        cx.notify();
    }

    fn begin_restore(&mut self, backup_id: String, origin: RestoreOrigin, cx: &mut Context<Self>) {
        let strings = self.locale.strings();
        self.restore_origin = origin;
        self.modal = Some(Modal::Busy {
            title: strings.backup_preparing_title.clone(),
            message: strings.backup_preparing_body.clone(),
        });
        let actions = self.actions.clone();
        let task = cx
            .background_executor()
            .spawn(async move { actions.prepare_restore(&backup_id) });
        self._flow_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| view.finish_prepare_restore(result, cx));
        }));
        cx.notify();
    }

    fn finish_prepare_restore(
        &mut self,
        result: Result<RestorePlan, String>,
        cx: &mut Context<Self>,
    ) {
        let strings = self.locale.strings();
        let origin = self.restore_origin;
        match result {
            Ok(plan) => {
                let selected = vec![true; plan.items.len()];
                self.modal = Some(Modal::RestoreConfirm {
                    plan,
                    overwrite: false,
                    selected,
                    origin,
                });
            }
            Err(error) => {
                let detail = Strings::fill(&strings.backups_action_error, &[("detail", &error)]);
                match origin {
                    RestoreOrigin::Backups => {
                        self.modal = Some(Modal::Backups {
                            error: Some(detail),
                        });
                    }
                    RestoreOrigin::History => {
                        self.history.error = Some(detail);
                        self.modal = None;
                    }
                }
            }
        }
        cx.notify();
    }

    fn set_restore_overwrite(&mut self, checked: bool, cx: &mut Context<Self>) {
        if let Some(Modal::RestoreConfirm { overwrite, .. }) = &mut self.modal {
            *overwrite = checked;
            cx.notify();
        }
    }

    fn toggle_restore_item(&mut self, index: usize, checked: bool, cx: &mut Context<Self>) {
        if let Some(Modal::RestoreConfirm { selected, .. }) = &mut self.modal
            && let Some(slot) = selected.get_mut(index)
        {
            *slot = checked;
            cx.notify();
        }
    }

    fn confirm_restore(&mut self, cx: &mut Context<Self>) {
        let Some(Modal::RestoreConfirm {
            plan,
            overwrite,
            selected,
            origin,
        }) = self.modal.as_ref()
        else {
            return;
        };
        let targets: Vec<LeftoverTarget> = plan
            .items
            .iter()
            .zip(selected.iter())
            .filter(|(_, selected)| **selected)
            .map(|(item, _)| item.target.clone())
            .collect();
        if targets.is_empty() {
            return;
        }
        let overwrite = *overwrite;
        let origin = *origin;
        let all_selected = targets.len() == plan.items.len();
        let Some(Modal::RestoreConfirm { plan, .. }) = self.modal.take() else {
            return;
        };
        let backup_id = plan.manifest.id;
        let target_count = targets.len();
        let strings = self.locale.strings();
        let start = self.tasks.start(
            strings.restore_running_title.clone(),
            TaskStage::BackupRestore {
                backup_id: backup_id.clone(),
                target_count,
            },
        );
        let task_id = start.id;
        let actions = self.actions.clone();
        let task_backup_id = backup_id.clone();
        let task = cx.background_executor().spawn(async move {
            if all_selected {
                actions.restore_backup(&task_backup_id, overwrite)
            } else {
                actions.restore_backup_selected(&task_backup_id, &targets, overwrite)
            }
        });
        self._flow_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                if view.tasks.finish(task_id) {
                    view.finish_restore(!all_selected, origin, result, cx);
                }
            });
        }));
        cx.notify();
    }

    fn finish_restore(
        &mut self,
        selected: bool,
        origin: RestoreOrigin,
        result: Result<RestoreReport, String>,
        cx: &mut Context<Self>,
    ) {
        let strings = self.locale.strings();
        match result {
            Ok(report) => {
                self.clear_leftover_cache();
                self.reload(cx);
                self.refresh_backups(cx);
                self.record_history(
                    HistoryKind::Restore {
                        backup_id: report.backup_id.clone(),
                        restored_targets: report.restored_count,
                        overwritten_targets: report.overwritten_count,
                        selected,
                    },
                    cx,
                );
                let mut outcome = TaskOutcome::new(
                    NoticeTone::Success,
                    strings.restore_success_title.clone(),
                    Strings::fill(
                        &strings.restore_success_body,
                        &[
                            ("count", &report.restored_count.to_string()),
                            ("overwritten", &report.overwritten_count.to_string()),
                        ],
                    ),
                );
                if origin == RestoreOrigin::Backups {
                    outcome = outcome.with_backups();
                }
                self.tasks.show_outcome(outcome);
            }
            Err(error) => {
                let detail = Strings::fill(&strings.backups_action_error, &[("detail", &error)]);
                match origin {
                    RestoreOrigin::Backups => {
                        self.modal = Some(Modal::Backups {
                            error: Some(detail),
                        });
                    }
                    RestoreOrigin::History => {
                        self.history.error = Some(detail);
                        self.modal = None;
                    }
                }
            }
        }
        cx.notify();
    }

    fn request_delete_backup(&mut self, backup: BackupSummary, cx: &mut Context<Self>) {
        self.modal = Some(Modal::DeleteBackupConfirm { backup });
        cx.notify();
    }

    fn confirm_delete_backup(&mut self, cx: &mut Context<Self>) {
        let Some(Modal::DeleteBackupConfirm { backup }) = self.modal.take() else {
            return;
        };
        let backup_id = backup.id;
        let strings = self.locale.strings();
        let start = self.tasks.start(
            strings.delete_running_title.clone(),
            TaskStage::BackupDelete {
                backup_id: backup_id.clone(),
            },
        );
        let task_id = start.id;
        let actions = self.actions.clone();
        let task_backup_id = backup_id.clone();
        let task = cx
            .background_executor()
            .spawn(async move { actions.delete_backup(&task_backup_id) });
        self._flow_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                if view.tasks.finish(task_id) {
                    view.finish_delete_backup(backup_id, result, cx);
                }
            });
        }));
        cx.notify();
    }

    fn finish_delete_backup(
        &mut self,
        backup_id: String,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        let strings = self.locale.strings();
        match result {
            Ok(()) => {
                self.refresh_backups(cx);
                self.tasks.show_outcome(
                    TaskOutcome::new(
                        NoticeTone::Success,
                        strings.delete_success_title.clone(),
                        Strings::fill(&strings.delete_success_body, &[("id", &backup_id)]),
                    )
                    .with_backups(),
                );
            }
            Err(error) => {
                self.modal = Some(Modal::Backups {
                    error: Some(Strings::fill(
                        &strings.backups_action_error,
                        &[("detail", &error)],
                    )),
                });
            }
        }
        cx.notify();
    }

    fn render_title_bar(
        &self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tokens = theme::tokens(cx);
        let theme_icon = if cx.theme().is_dark() {
            IconName::Sun
        } else {
            IconName::Moon
        };
        let high_contrast_reason = self
            .resolved_appearance
            .high_contrast
            .then_some(strings.settings_high_contrast.as_str());
        TitleBar::new().bg(tokens.chrome).child(
            h_flex()
                .flex_1()
                .items_center()
                .justify_between()
                .pr(metrics::SPACE_2)
                .child(
                    h_flex()
                        .items_center()
                        .gap(metrics::SPACE_2)
                        .child(
                            Icon::new(IconName::Package)
                                .with_size(metrics::ICON_MD)
                                .text_color(tokens.accent),
                        )
                        .child(
                            div()
                                .text_size(metrics::FONT_LG)
                                .font_semibold()
                                .child("unis"),
                        ),
                )
                .child(
                    h_flex()
                        // Without an occluding hitbox the title bar's drag area
                        // wins the platform hit test and swallows these clicks.
                        .occlude()
                        .items_center()
                        .gap(metrics::SPACE_1)
                        .child(
                            Button::new("language-toggle")
                                .ghost()
                                .xsmall()
                                .disabled(self.modal.is_some())
                                .label(strings.switch_language_short.clone())
                                .tooltip(strings.switch_language.clone())
                                .accessibility_label(strings.switch_language.clone())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_locale(window, cx);
                                })),
                        )
                        .child(
                            Button::new("theme-toggle")
                                .ghost()
                                .small()
                                .disabled(
                                    self.modal.is_some()
                                        || self.resolved_appearance.high_contrast,
                                )
                                .icon(theme_icon)
                                .tooltip(if self.resolved_appearance.high_contrast {
                                    strings.settings_high_contrast.clone()
                                } else {
                                    strings.toggle_theme.clone()
                                })
                                .accessibility_label(option_accessibility_label(
                                    &strings.toggle_theme,
                                    high_contrast_reason,
                                ))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_theme(window, cx);
                                })),
                        ),
                ),
        )
    }

    fn render_toolbar(
        &self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tokens = theme::tokens(cx);
        let backup_label = match self.backups.items.as_deref() {
            Some(items) if !items.is_empty() => Strings::fill(
                &strings.backups_button_count,
                &[("count", &items.len().to_string())],
            ),
            _ => strings.backups.clone(),
        };
        h_flex()
            .id("inventory-toolbar")
            .test_support()
            .h(metrics::TOOLBAR_HEIGHT)
            .flex_shrink_0()
            .items_center()
            .gap(metrics::SPACE_3)
            .px(metrics::SPACE_4)
            .border_b_1()
            .border_color(tokens.border)
            .bg(tokens.chrome)
            .child(
                div()
                    .id("search-container")
                    .test_support()
                    .w(metrics::SEARCH_WIDTH)
                    .min_w(metrics::SEARCH_MIN_WIDTH)
                    .flex_shrink(1.)
                    .child(search_input(
                        &self.search,
                        strings.search_label.clone(),
                        &tokens,
                    )),
            )
            .child(div().flex_1())
            .child(
                Button::new("find-owner")
                    .secondary()
                    .small()
                    .icon(IconName::Inspector)
                    .label(strings.owner_action.clone())
                    .tooltip(strings.owner_action_tooltip.clone())
                    .accessibility_label(strings.owner_action_tooltip.clone())
                    .disabled(self.tasks.active().is_some())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_ownership_dialog(window, cx);
                    })),
            )
            .child(
                Button::new("open-backups")
                    .secondary()
                    .small()
                    .icon(IconName::ArchiveRestore)
                    .label(backup_label)
                    .tooltip(strings.backups_tooltip.clone())
                    .accessibility_label(strings.backups_tooltip.clone())
                    .on_click(cx.listener(|this, _, window, cx| this.open_backups(window, cx))),
            )
            .child(
                Button::new("refresh-list")
                    .secondary()
                    .small()
                    .icon(IconName::RefreshCw)
                    .label(strings.refresh.clone())
                    .loading(self.loading)
                    .disabled(self.loading)
                    .tooltip(strings.refresh_tooltip.clone())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reload(cx);
                    })),
            )
    }

    fn render_navigation(
        &self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tokens = theme::tokens(cx);
        let entity = cx.entity();
        let entries = [
            (
                InventoryPage::Software,
                "nav-software",
                IconName::Package,
                strings.page_software.clone(),
            ),
            (
                InventoryPage::StoreApps,
                "nav-store-apps",
                IconName::Store,
                strings.page_store_apps.clone(),
            ),
            (
                InventoryPage::SystemComponents,
                "nav-system-components",
                IconName::Cpu,
                strings.page_system_components.clone(),
            ),
            (
                InventoryPage::Updates,
                "nav-updates",
                IconName::RefreshCw,
                strings.page_updates.clone(),
            ),
            (
                InventoryPage::History,
                "nav-history",
                IconName::Clock,
                strings.page_history.clone(),
            ),
            (
                InventoryPage::Cleanup,
                "nav-cleanup",
                IconName::BrushCleaning,
                strings.page_cleanup.clone(),
            ),
            (
                InventoryPage::Settings,
                "nav-settings",
                IconName::Settings,
                strings.settings.clone(),
            ),
        ];
        let total = entries.len();
        h_flex()
            .id("top-navigation")
            .test_support()
            .h(metrics::NAVIGATION_HEIGHT)
            .flex_shrink_0()
            .items_center()
            .px(metrics::SPACE_4)
            .bg(tokens.chrome)
            .child(
                Tabs::new("inventory-navigation")
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_1)
                    .children(entries.into_iter().enumerate().map(
                        |(index, (page, id, icon, label))| {
                            let selected = self.page == page;
                            let entity = entity.clone();
                            Tab::new(id)
                                .selected(selected)
                                .set_position(index + 1, total)
                                .accessibility_label(label.clone())
                                .h(metrics::NAVIGATION_TAB_HEIGHT)
                                .px(metrics::SPACE_3)
                                .gap(metrics::SPACE_2)
                                .rounded(metrics::RADIUS_MD)
                                .text_size(metrics::FONT_SM)
                                .font_weight(if selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if selected {
                                    tokens.accent_text
                                } else {
                                    tokens.text_muted
                                })
                                .when(selected, |this| this.bg(tokens.accent_subtle))
                                .cursor_pointer()
                                .hover(move |style| {
                                    style.bg(if selected {
                                        tokens.accent_subtle
                                    } else {
                                        tokens.hover
                                    })
                                })
                                .focus_visible(|style| style.bg(tokens.accent_subtle))
                                .on_click(move |_, window, cx| {
                                    entity.update(cx, |this, cx| {
                                        this.select_page(page, window, cx);
                                    });
                                })
                                .child(Icon::new(icon).with_size(metrics::ICON_SM).text_color(
                                    if selected {
                                        tokens.accent_text
                                    } else {
                                        tokens.text_muted
                                    },
                                ))
                                .child(label)
                        },
                    )),
            )
    }

    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let strings = self.locale.strings();
        let tokens = theme::tokens(cx);
        let modal = self.render_modal(strings, window, cx);
        let review_strip =
            (self.detached_review.is_some() && self.modal.is_none() && !self.tasks.has_bar())
                .then(|| self.render_review_strip(strings, cx));
        let task_bar = self
            .tasks
            .has_bar()
            .then(|| self.render_task_bar(strings, window, cx));
        let toolbar = if self.page.category().is_some() {
            Some(self.render_toolbar(strings, cx))
        } else {
            None
        };
        let quick_filter_bar = if self.page.category().is_some() {
            Some(self.render_quick_filter_bar(strings, cx))
        } else {
            None
        };
        let reappearance_banner = if self.page.category().is_some() {
            self.render_reappearance_banner(strings, cx)
        } else {
            None
        };
        let batch_queue_bar = if self.page.category().is_some() {
            self.render_batch_queue_bar(strings, cx)
        } else {
            None
        };
        let context_menu = self.render_context_menu_overlay(strings, window, cx);
        let drop_overlay = cx.has_active_drag().then(|| {
            crate::locator::render_external_drop_overlay(
                self.tasks.active().is_some(),
                strings,
                &tokens,
                cx,
            )
        });
        v_flex()
            .id("unis-inventory")
            .track_focus(&self.page_focus)
            .key_context("UnisInventory")
            .test_support()
            .relative()
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| {
                    this.navigate_history(NavigationDirection::Back, window, cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| {
                    this.navigate_history(NavigationDirection::Forward, window, cx);
                    cx.stop_propagation();
                }),
            )
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.handle_external_drop(paths.paths(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.focus_search(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenLocator, window, cx| {
                if this.modal.is_none() {
                    this.open_ownership_dialog(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowShortcuts, window, cx| {
                this.open_shortcuts_modal(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseModal, window, cx| {
                this.dismiss_modal(window, cx);
            }))
            .on_action(cx.listener(|this, _: &UninstallSelected, window, cx| {
                this.uninstall_selected(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextPage, window, cx| {
                if this.modal.is_none() {
                    this.step_page(false, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PreviousPage, window, cx| {
                if this.modal.is_none() {
                    this.step_page(true, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowSoftware, window, cx| {
                if this.modal.is_none() {
                    this.select_page(InventoryPage::Software, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowStoreApps, window, cx| {
                if this.modal.is_none() {
                    this.select_page(InventoryPage::StoreApps, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowSystemComponents, window, cx| {
                if this.modal.is_none() {
                    this.select_page(InventoryPage::SystemComponents, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowUpdates, window, cx| {
                if this.modal.is_none() {
                    this.select_page(InventoryPage::Updates, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowHistory, window, cx| {
                if this.modal.is_none() {
                    this.select_page(InventoryPage::History, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowCleanup, window, cx| {
                if this.modal.is_none() {
                    this.select_page(InventoryPage::Cleanup, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowSettings, window, cx| {
                if this.modal.is_none() {
                    this.select_page(InventoryPage::Settings, window, cx);
                }
            }))
            .size_full()
            .bg(theme::root_fill(&self.resolved_appearance, &tokens))
            .text_color(tokens.text)
            .child(self.render_title_bar(strings, cx))
            .child(self.render_navigation(strings, cx))
            .when_some(toolbar, |this, toolbar| this.child(toolbar))
            .when_some(quick_filter_bar, |this, bar| this.child(bar))
            .when_some(reappearance_banner, |this, banner| this.child(banner))
            .when_some(batch_queue_bar, |this, bar| this.child(bar))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child(self.render_active_page(strings, window, cx)),
            )
            .when_some(review_strip, |this, strip| this.child(strip))
            .when_some(task_bar, |this, bar| this.child(bar))
            .child(self.render_status_bar(strings, cx))
            .when_some(modal, |this, modal| this.child(modal))
            .when_some(context_menu, |this, menu| this.child(menu))
            .when_some(drop_overlay, |this, overlay| this.child(overlay))
    }

    fn render_active_page(
        &mut self,
        strings: &'static Strings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = match self.page {
            InventoryPage::Settings => self.render_settings_page(strings, window, cx),
            InventoryPage::History => self.render_history_page(strings, cx),
            InventoryPage::Cleanup => self.render_cleanup_page(strings, window, cx),
            _ => self.render_content(strings, window, cx),
        };
        let spec = theme::motion_spec(theme::effective_motion(cx));
        let now = cx.background_executor().now();
        let Some(motion) = self.page_motion else {
            return content;
        };
        let progress = theme::motion_progress(motion.started_at, now, spec.page_fade);
        if progress >= 1.0 || spec.page_fade.is_zero() {
            self.page_motion = None;
            return content;
        }
        theme::request_render_frame(window, cx.entity().entity_id());
        let eased = theme::ease_out_cubic(progress);
        v_flex()
            .size_full()
            .overflow_hidden()
            .opacity(theme::entrance_opacity(eased))
            .relative()
            .left(spec.page_offset * (1.0 - eased) * motion.direction)
            .child(content)
            .into_any_element()
    }

    fn render_content(
        &mut self,
        strings: &'static Strings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(snapshot) = self.snapshot.clone() else {
            return if let Some(error) = self.error.clone() {
                self.render_error_state(strings, &error, cx)
                    .into_any_element()
            } else {
                self.render_loading_state(strings, cx).into_any_element()
            };
        };

        if snapshot.is_empty() {
            return self.render_empty_state(strings, cx).into_any_element();
        }

        let now = cx.background_executor().now();
        let details_frame = self.details_pane_frame(now, theme::effective_motion(cx));
        if self.details_motion.is_some() {
            theme::request_render_frame(window, cx.entity().entity_id());
        }
        let mut content = h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(self.render_list_area(strings, window, cx));
        if let Some((width, opacity)) = details_frame {
            content = content.child(self.render_details(width, opacity, strings, cx));
        }
        content.into_any_element()
    }

    pub(crate) fn default_cleanup_mode(&self) -> CleanupMode {
        if self.settings.default_backup_before_cleanup {
            CleanupMode::Backup
        } else {
            CleanupMode::Permanent
        }
    }

    fn render_list_area(
        &mut self,
        strings: &'static Strings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        let motion = theme::motion_spec(theme::effective_motion(cx));
        let now = cx.background_executor().now();
        let view_id = cx.entity().entity_id();
        self.table.update(cx, |table, _| {
            table.delegate_mut().begin_render_frame(motion, now);
        });
        self.table_exits
            .retain(|exit| now.saturating_duration_since(exit.removed_at) < motion.row_fade);
        let scroll_handle = self
            .table
            .read(cx)
            .vertical_scroll_handle
            .0
            .borrow()
            .base_handle
            .clone();
        let current_scroll = scroll_handle.offset().y;
        let column_widths = self
            .table
            .read(cx)
            .delegate()
            .display_column_widths()
            .to_array();
        let exit_elements = self
            .table_exits
            .iter()
            .filter_map(|exit| {
                let frame = row_motion::leave(motion, exit.removed_at, now);
                frame.active.then(|| {
                    let local_top = exit.top - metrics::TABLE_HEADER_HEIGHT
                        + (current_scroll - exit.scroll_offset);
                    render_table_row_exit(
                        exit,
                        frame.opacity,
                        local_top,
                        column_widths,
                        &self.icons,
                        strings,
                        &tokens,
                        cx,
                    )
                })
            })
            .collect::<Vec<_>>();
        if !exit_elements.is_empty() {
            theme::request_render_frame(window, view_id);
        }
        let rows_count = self.table.read(cx).delegate().rows_count(cx);
        let smooth_scroll = matches!(self.resolved_appearance.motion, EffectiveMotion::Full);
        v_flex()
            .id("list-area")
            .test_support()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .when_some(self.error.clone(), |this, error| {
                this.child(self.render_error_banner(strings, &error, cx))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(rows_count == 0, |this| {
                        this.child(self.render_no_results(strings, cx))
                    })
                    .when(rows_count > 0, |this| {
                        this.child(SmoothScroll::new(
                            "inventory-smooth-scroll",
                            scroll_handle,
                            DataTable::new(&self.table)
                                .with_size(gpui_kit::component::Size::Size(
                                    metrics::TABLE_ROW_HEIGHT,
                                ))
                                .stripe(false)
                                .bordered(false)
                                .header_row_height(metrics::TABLE_HEADER_HEIGHT),
                            smooth_scroll,
                        ))
                    })
                    .when(!exit_elements.is_empty(), |this| {
                        this.child(
                            div()
                                .absolute()
                                .top(metrics::TABLE_HEADER_HEIGHT)
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .overflow_hidden()
                                .children(exit_elements),
                        )
                    }),
            )
            .bg(theme::page_background(&self.resolved_appearance, &tokens))
    }

    fn render_loading_state(
        &self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        loading_state_view(
            tokens.text_muted,
            &tokens,
            strings.loading_title.clone(),
            strings.loading_body.clone(),
        )
    }

    fn render_error_state(
        &mut self,
        strings: &'static Strings,
        error: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        state_view(
            IconName::CircleAlert,
            tokens.danger,
            &tokens,
            strings.error_title.clone(),
            strings.error_body.clone(),
        )
        .child(
            div()
                .max_w(px(440.))
                .text_center()
                .text_size(metrics::FONT_XS)
                .text_color(tokens.text_muted)
                .child(Strings::fill(&strings.error_detail, &[("detail", error)])),
        )
        .child(
            action_button("retry-load", strings.retry.clone(), ActionTone::Primary).on_click(
                cx.listener(|this, _, _, cx| {
                    this.reload(cx);
                }),
            ),
        )
    }

    fn render_error_banner(
        &mut self,
        strings: &'static Strings,
        error: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(metrics::SPACE_2)
            .px(metrics::SPACE_4)
            .py(metrics::SPACE_2)
            .border_b_1()
            .border_color(tokens.border)
            .bg(tokens.muted)
            .child(
                Icon::new(IconName::CircleAlert)
                    .with_size(metrics::ICON_SM)
                    .text_color(tokens.danger),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(metrics::FONT_SM)
                    .truncate()
                    .child(strings.status_error.clone()),
            )
            .child(
                div()
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
                    .truncate()
                    .child(error.to_string()),
            )
            .child(
                action_button("retry-banner", strings.retry.clone(), ActionTone::Quiet).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.reload(cx);
                    }),
                ),
            )
    }

    fn render_empty_state(
        &self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        state_view(
            IconName::Package,
            tokens.text_muted,
            &tokens,
            strings.empty_title.clone(),
            strings.empty_body.clone(),
        )
    }

    fn render_no_results(
        &mut self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        let searching = !self.filter.query.trim().is_empty();
        let filtering = self.filter.quick != unis_core::QuickFilter::All;
        let (title, body) = if searching {
            (
                strings.no_results_title.clone(),
                strings.no_results_body.clone(),
            )
        } else if filtering {
            (
                strings.filter_no_results_title.clone(),
                strings.filter_no_results_body.clone(),
            )
        } else {
            (
                strings.empty_category_title.clone(),
                strings.empty_category_body.clone(),
            )
        };
        let state = state_view(IconName::Search, tokens.text_muted, &tokens, title, body);
        state.when(searching || filtering, |this| {
            this.child(
                action_button(
                    "clear-filters",
                    if searching {
                        strings.clear_filters.clone()
                    } else {
                        strings.filter_clear_quick.clone()
                    },
                    ActionTone::Secondary,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if searching {
                        this.clear_filters(window, cx);
                    } else {
                        this.set_quick_filter(unis_core::QuickFilter::All, cx);
                    }
                })),
            )
        })
    }

    fn render_details(
        &mut self,
        width: f32,
        opacity: f32,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = theme::tokens(cx);
        let selected = {
            let table = self.table.read(cx);
            table
                .selected_row()
                .and_then(|row| table.delegate().app_at(row))
                .cloned()
        };
        let content = match selected {
            Some(app) => {
                self.ensure_app_enrichment(&app, cx);
                let animation_id = format!("app-details-enter-{}", app.id);
                let body = v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.render_app_details(strings, &app, cx))
                    .child(self.render_details_actions(strings, &app, cx));
                theme::with_entrance(body, animation_id, cx, theme::MOTION_FAST, px(0.))
            }
            None => self.render_details_empty(strings, cx).into_any_element(),
        };
        v_flex()
            .id("details-pane")
            .test_support()
            .w(px(width.max(0.0)))
            .flex_shrink_0()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .opacity(opacity.clamp(0.0, 1.0))
            .border_l_1()
            .border_color(tokens.border)
            .bg(theme::page_background(&self.resolved_appearance, &tokens))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .px(metrics::SPACE_4)
                    .h(metrics::TABLE_HEADER_HEIGHT)
                    .border_b_1()
                    .border_color(tokens.border)
                    .child(pane_heading(strings.details_title.clone(), cx)),
            )
            .child(content)
            .into_any_element()
    }

    fn render_details_empty(
        &self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        state_view(
            IconName::Info,
            tokens.text_muted,
            &tokens,
            strings.details_empty_title.clone(),
            strings.details_empty_body.clone(),
        )
    }

    fn render_app_details(
        &self,
        strings: &'static Strings,
        app: &InstalledApp,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        let scroll_handle = self.details_scroll.clone();
        let smooth = matches!(self.resolved_appearance.motion, EffectiveMotion::Full);
        let mono_font = cx.theme().mono_font_family.clone();
        let unknown = || strings.unknown.clone();

        let publisher = app
            .publisher
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(unknown);
        let version = app
            .version
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(unknown);
        let size = app
            .estimated_size_kb
            .map(format_size_kb)
            .unwrap_or_else(unknown);
        let install_date = app
            .install_date
            .as_deref()
            .and_then(format_install_date)
            .unwrap_or_else(unknown);
        let scope = match app.install_scope {
            InstallScope::Machine => strings.scope_machine.clone(),
            InstallScope::CurrentUser => strings.scope_current_user.clone(),
        };
        let source = match &app.source {
            AppSource::Msi { .. } => strings.source_msi.clone(),
            AppSource::Registry { view, .. } => Strings::fill(
                &strings.source_registry,
                &[(
                    "view",
                    match view {
                        unis_core::RegistryView::Registry64 => "64",
                        unis_core::RegistryView::Registry32 => "32",
                    },
                )],
            ),
            AppSource::Appx { .. } => strings.source_appx.clone(),
        };
        let uninstall = app
            .uninstall_string
            .clone()
            .filter(|value| !value.trim().is_empty());
        let uninstall_fallback = match &app.source {
            AppSource::Msi { .. } => strings.msi_managed_uninstall.clone(),
            AppSource::Registry { .. } => unknown(),
            AppSource::Appx { .. } => strings.appx_settings_managed.clone(),
        };
        let quiet_fallback = if is_appx(app) {
            strings.appx_settings_managed.clone()
        } else {
            strings.unknown.clone()
        };
        let quiet_uninstall = app
            .quiet_uninstall_string
            .clone()
            .filter(|value| !value.trim().is_empty());
        let install_location = app
            .install_location
            .as_ref()
            .map(|path| path.display().to_string())
            .filter(|value| !value.trim().is_empty());

        v_flex()
            .id("app-details-scroll")
            .test_support()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(SmoothScroll::new(
                "app-details-smooth-scroll",
                self.details_scroll.clone(),
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .h_full()
                    .w_full()
                    .child(
                        v_flex()
                            .id("app-details-scroll-area")
                            .test_support()
                            .size_full()
                            .track_scroll(&scroll_handle)
                            .overflow_y_scroll()
                            .p(metrics::SPACE_4)
                            .gap(metrics::SPACE_4)
                            .child(
                                h_flex()
                                    .items_start()
                                    .gap(metrics::SPACE_3)
                                    .child(app_icon(
                                        &app.name,
                                        self.icons.get(&app.id),
                                        metrics::AVATAR_LG,
                                        cx,
                                    ))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(metrics::SPACE_1)
                                            .child(
                                                div()
                                                    .text_size(metrics::FONT_XL)
                                                    .font_semibold()
                                                    .line_clamp(3)
                                                    .child(app.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(metrics::FONT_SM)
                                                    .text_color(tokens.text_muted)
                                                    .child(publisher),
                                            ),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap(metrics::SPACE_1)
                                    .when(app.system_component, |this| {
                                        this.child(flag_badge(
                                            strings.badge_system_component.clone(),
                                            tokens.warning,
                                            tokens.muted,
                                        ))
                                    })
                                    .when(app.is_update, |this| {
                                        this.child(flag_badge(
                                            strings.badge_update.clone(),
                                            tokens.warning,
                                            tokens.muted,
                                        ))
                                    })
                                    .child(pill(scope, tokens.muted, tokens.text))
                                    .child(pill(source, tokens.accent_subtle, tokens.accent)),
                            )
                            .child(div().h(px(1.)).w_full().bg(tokens.border))
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(metrics::SPACE_2)
                                    .child(detail_fact(
                                        strings.detail_version.clone(),
                                        version,
                                        &tokens,
                                    ))
                                    .child(detail_fact(strings.detail_size.clone(), size, &tokens))
                                    .child(detail_fact(
                                        strings.detail_install_date.clone(),
                                        install_date,
                                        &tokens,
                                    )),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(metrics::SPACE_3)
                                    .when_some(
                                        self.render_details_intelligence(app, strings, &tokens, cx),
                                        |this, intel| this.child(intel),
                                    )
                                    .child(detail_code_field(
                                        strings.detail_install_location.clone(),
                                        "copy-install-location",
                                        install_location,
                                        strings.unknown.clone(),
                                        strings,
                                        &tokens,
                                        &mono_font,
                                    ))
                                    .child(detail_code_field(
                                        strings.detail_uninstall_command.clone(),
                                        "copy-uninstall-command",
                                        uninstall,
                                        uninstall_fallback,
                                        strings,
                                        &tokens,
                                        &mono_font,
                                    ))
                                    .child(detail_code_field(
                                        strings.detail_quiet_uninstall_command.clone(),
                                        "copy-quiet-uninstall-command",
                                        quiet_uninstall,
                                        quiet_fallback,
                                        strings,
                                        &tokens,
                                        &mono_font,
                                    )),
                            ),
                    )
                    .child(
                        vertical_scrollbar_overlay("app-details-scrollbar-overlay", &scroll_handle)
                            .test_support(),
                    ),
                smooth,
            ))
    }

    fn render_details_actions(
        &self,
        strings: &'static Strings,
        app: &InstalledApp,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        let install_location = app.install_location.clone();
        let reg_path = registry_key_display_path(app);
        let has_quick_links = install_location.is_some() || reg_path.is_some();
        let app = app.clone();
        let appx = is_appx(&app);
        let appx_remove_enabled = appx && self.settings.high_risk.allow_appx_removal;
        let appx_remove_app = app.clone();
        let button = if appx {
            let accessibility_label =
                Strings::fill(&strings.appx_manage_tooltip, &[("app", &app.name)]);
            Button::new("manage-appx")
                .secondary()
                .small()
                .w_full()
                .icon(IconName::Settings)
                .label(strings.appx_manage_action.clone())
                .tooltip(strings.appx_manage_tooltip.clone())
                .accessibility_label(accessibility_label)
                .disabled(self.tasks.active().is_some())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_uninstall_dialog(app.clone(), window, cx);
                }))
                .into_any_element()
        } else {
            let accessibility_label =
                Strings::fill(&strings.uninstall_dialog_title, &[("app", &app.name)]);
            Button::new("uninstall-app")
                .warning()
                .small()
                .w_full()
                .icon(IconName::Broom)
                .label(strings.uninstall_action.clone())
                .tooltip(strings.uninstall_action_tooltip.clone())
                .accessibility_label(accessibility_label)
                .disabled(self.tasks.active().is_some())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_uninstall_dialog(app.clone(), window, cx);
                }))
                .into_any_element()
        };
        v_flex()
            .id("details-actions")
            .test_support()
            .flex_shrink_0()
            .w_full()
            .gap(metrics::SPACE_2)
            .px(metrics::SPACE_4)
            .py(metrics::SPACE_3)
            .border_t_1()
            .border_color(tokens.border)
            .when(has_quick_links, |this| {
                this.child(
                    h_flex()
                        .w_full()
                        .gap(metrics::SPACE_2)
                        .when_some(install_location.clone(), |row, folder| {
                            row.child(
                                Button::new("details-open-folder")
                                    .secondary()
                                    .xsmall()
                                    .flex_1()
                                    .icon(IconName::Inspector)
                                    .label(strings.details_open_folder.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_install_folder(folder.clone(), cx);
                                    })),
                            )
                        })
                        .when_some(reg_path.clone(), |row, key_path| {
                            row.child(
                                Button::new("details-open-regedit")
                                    .secondary()
                                    .xsmall()
                                    .flex_1()
                                    .icon(IconName::Settings)
                                    .label(strings.details_open_regedit.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_registry_key(key_path.clone(), cx);
                                    })),
                            )
                        }),
                )
            })
            .when(appx_remove_enabled, |this| {
                this.child(
                    action_button(
                        "details-remove-appx",
                        strings.appx_remove_action.clone(),
                        ActionTone::Danger,
                    )
                    .w_full()
                    .disabled(self.tasks.active().is_some())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_appx_remove_confirm(appx_remove_app.clone(), window, cx);
                    })),
                )
            })
            .child(button)
    }

    fn render_modal(
        &mut self,
        strings: &'static Strings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let now = cx.background_executor().now();
        let Some(current) = self.modal.as_ref() else {
            self.modal_motion = None;
            return None;
        };
        let key = modal_motion_key(current);
        let view_id = cx.entity().entity_id();
        let level = self.resolved_appearance.motion;
        let spec = theme::motion_spec(level);
        let motion = match self.modal_motion {
            Some(mut motion) if motion.kind == key => {
                motion.spec = spec;
                if motion.replaced_at.is_some() {
                    motion.content_fade = theme::MOTION_FAST.min(spec.modal_fade);
                }
                motion
            }
            Some(mut motion) => {
                motion.kind = key;
                motion.spec = spec;
                motion.replaced_at =
                    (!theme::MOTION_FAST.is_zero() && !spec.modal_fade.is_zero()).then_some(now);
                motion.content_fade = theme::MOTION_FAST.min(spec.modal_fade);
                motion
            }
            None => ModalMotion {
                kind: key,
                opened_at: now,
                replaced_at: None,
                content_fade: theme::MOTION_FAST.min(spec.modal_fade),
                spec,
            },
        };
        self.modal_motion = Some(motion);
        let open_progress = theme::motion_progress(motion.opened_at, now, motion.spec.modal_fade);
        let content_progress = match motion.replaced_at {
            Some(replaced_at) => theme::motion_progress(replaced_at, now, motion.content_fade),
            None => 1.0,
        };
        if open_progress < 1.0 || content_progress < 1.0 {
            theme::request_render_frame(window, view_id);
        }
        let open_eased = theme::ease_out_cubic(open_progress);
        let opacity = if motion.spec.modal_fade.is_zero() {
            1.0
        } else {
            theme::entrance_opacity(open_eased)
        };
        let tokens = theme::tokens(cx);
        let modal = self.modal.as_ref()?;
        let tall_leftover_preview = matches!(
            modal,
            Modal::Leftovers { view, .. } if !view.read(cx).session().preview().is_empty()
        );
        let (width, card): (Pixels, AnyElement) = match modal {
            Modal::OwnershipLookup {
                input,
                window_filter,
                error,
                busy,
            } => (
                px(600.),
                self.render_ownership_lookup_modal(
                    input,
                    window_filter,
                    error.as_deref(),
                    *busy,
                    strings,
                    &tokens,
                    cx,
                ),
            ),
            Modal::OwnershipResult {
                lookup,
                notice,
                reveal_error,
            } => (
                px(620.),
                self.render_ownership_result_modal(
                    lookup,
                    notice.as_deref(),
                    reveal_error.as_deref(),
                    strings,
                    &tokens,
                    cx,
                ),
            ),
            Modal::UninstallConfirm { app, mode, plan } => (
                px(520.),
                self.render_uninstall_confirm(app, *mode, plan.as_ref(), strings, &tokens, cx),
            ),
            Modal::Busy { title, message } => {
                (px(440.), render_busy_modal(title, message, &tokens))
            }
            Modal::Notice {
                tone,
                title,
                body,
                show_backups,
            } => (
                px(460.),
                self.render_notice_modal(*tone, title, body, *show_backups, strings, &tokens, cx),
            ),
            Modal::Leftovers {
                view,
                app_name,
                reboot_required,
                rescan,
                cleanup,
                ..
            } => (
                px(780.),
                self.render_leftovers_modal(
                    view,
                    app_name,
                    *reboot_required,
                    rescan,
                    cleanup,
                    strings,
                    &tokens,
                    cx,
                ),
            ),
            Modal::CleanupConfirm {
                view,
                app_name,
                reboot_required,
                mode,
                ..
            } => (
                px(540.),
                self.render_cleanup_confirm(
                    view,
                    app_name,
                    *reboot_required,
                    *mode,
                    strings,
                    &tokens,
                    cx,
                ),
            ),
            Modal::SlimConfirm {
                app_name,
                plan,
                mode,
            } => (
                px(540.),
                self.render_slim_confirm(app_name, plan, *mode, strings, &tokens, cx),
            ),
            Modal::BrokenRefCleanupConfirm { candidates, backup } => (
                px(620.),
                self.render_broken_ref_cleanup_confirm(candidates, *backup, strings, &tokens, cx),
            ),
            Modal::Backups { error } => (
                px(760.),
                self.render_backups_modal(error.as_deref(), strings, &tokens, cx),
            ),
            Modal::RestoreConfirm {
                plan,
                overwrite,
                selected,
                origin,
            } => (
                px(580.),
                self.render_restore_confirm(
                    plan, *overwrite, selected, *origin, strings, &tokens, cx,
                ),
            ),
            Modal::DeleteBackupConfirm { backup } => (
                px(500.),
                self.render_delete_backup_confirm(backup, strings, &tokens, cx),
            ),
            Modal::SelfUninstallConfirm { installed } => (
                px(500.),
                self.render_self_uninstall_confirm(*installed, strings, &tokens, cx),
            ),
            Modal::Shortcuts => (px(620.), self.render_shortcuts_modal(strings, &tokens, cx)),
            Modal::AppxRemoveConfirm {
                app,
                full_name,
                is_system,
            } => (
                px(520.),
                self.render_appx_remove_confirm(app, full_name, *is_system, strings, &tokens, cx),
            ),
            Modal::ForceRemovalConfirm { app, plan } => (
                px(560.),
                self.render_force_removal_confirm(app, plan, strings, &tokens, cx),
            ),
            Modal::PermissionDenied { recovery } => (
                px(480.),
                self.render_permission_denied_modal(recovery, strings, &tokens, cx),
            ),
        };
        let viewport = self.layout_viewport(window);
        let backdrop_height = f32::from(viewport.height)
            - f32::from(TITLE_BAR_HEIGHT)
            - f32::from(self.workspace_footer_height());
        let content_height = (backdrop_height - 2.0 * f32::from(metrics::SPACE_4)).max(1.0);
        let available_width = f32::from(viewport.width) - 2.0 * f32::from(metrics::SPACE_4);
        let card_width = px((f32::from(width)).min(available_width * 0.94).max(1.0));
        let card_height_limit = px(content_height * 0.92);
        let content_opacity = match motion.replaced_at {
            Some(_) if !motion.content_fade.is_zero() => theme::ease_out_cubic(content_progress),
            _ => 1.0,
        };
        let card_content = if content_opacity < 1.0 {
            div()
                .size_full()
                .opacity(content_opacity)
                .child(card)
                .into_any_element()
        } else {
            card
        };
        let card = div()
            .id("modal-card")
            .test_support()
            .w(card_width)
            .flex_shrink_0()
            .when(tall_leftover_preview, |this| {
                this.h(px(content_height * 0.88))
            })
            .max_h(card_height_limit)
            .min_h_0()
            .overflow_hidden()
            .rounded(metrics::RADIUS_LG)
            .border_1()
            .border_color(tokens.border)
            .bg(tokens.surface)
            .text_color(tokens.text)
            .flex()
            .flex_col()
            .child(card_content);
        // Full motion reveals the whole card (surface, border, shadow, and
        // content) inside a centered clip that grows from `modal_scale` to
        // 100%. GPUI has no subtree transform, so growing the clip keeps the
        // text sharp and its layout unchanged while still reading as a
        // short scale-up instead of a hard cut.
        let reveal = 1.0 - (1.0 - motion.spec.modal_scale) * (1.0 - open_eased);
        let clip_width = px(f32::from(card_width) * reveal);
        let offset = motion.spec.modal_offset * (1.0 - open_eased);
        let card = div()
            .id("modal-entrance")
            .test_support()
            .relative()
            .top(offset)
            .w(clip_width)
            .flex()
            .justify_center()
            .rounded(metrics::RADIUS_LG)
            .bg(tokens.surface)
            .shadow(theme::modal_shadow(&tokens))
            .when(reveal < 1.0, |this| this.overflow_hidden())
            .child(card);
        let mut backdrop = div()
            .id("modal-backdrop")
            .test_support()
            .track_focus(&self.modal_focus)
            .key_context("UnisModal")
            .absolute()
            .top(TITLE_BAR_HEIGHT)
            .left_0()
            .right_0()
            .bottom(self.workspace_footer_height())
            .flex()
            .items_center()
            .justify_center()
            .p(metrics::SPACE_4)
            .bg(tokens.overlay)
            .occlude()
            .child(card)
            .focus_trap("modal-backdrop", &self.modal_focus);
        if opacity < 1.0 {
            backdrop = backdrop.opacity(opacity);
        }
        backdrop = backdrop
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| {
                    this.navigate_history(NavigationDirection::Back, window, cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| {
                    this.navigate_history(NavigationDirection::Forward, window, cx);
                    cx.stop_propagation();
                }),
            );
        Some(backdrop.into_any_element())
    }

    fn scroll_body(&self, content: AnyElement, tokens: &theme::Tokens) -> AnyElement {
        modal_scroll_body(
            content,
            tokens,
            self.modal_scroll.clone(),
            matches!(self.resolved_appearance.motion, EffectiveMotion::Full),
        )
    }

    fn render_history_page(&self, strings: &'static Strings, cx: &mut Context<Self>) -> AnyElement {
        let tokens = theme::tokens(cx);
        let offset = self.history.utc_offset_seconds;
        let entries = &self.history.history.entries;
        let uninstalls = entries
            .iter()
            .filter(|entry| matches!(&entry.kind, HistoryKind::Uninstall { .. }))
            .count();
        let cleanups = entries
            .iter()
            .filter(|entry| matches!(&entry.kind, HistoryKind::Cleanup { .. }))
            .count();
        let restores = entries
            .iter()
            .filter(|entry| matches!(&entry.kind, HistoryKind::Restore { .. }))
            .count();
        let history_summary = Strings::fill(
            &strings.history_summary,
            &[
                ("total", &entries.len().to_string()),
                ("uninstalls", &uninstalls.to_string()),
                ("cleanups", &cleanups.to_string()),
                ("restores", &restores.to_string()),
            ],
        );
        let header = h_flex()
            .flex_shrink_0()
            .w_full()
            .justify_center()
            .border_b_1()
            .border_color(tokens.border)
            .bg(theme::page_background(&self.resolved_appearance, &tokens))
            .child(
                v_flex()
                    .w_full()
                    .max_w(metrics::SETTINGS_CONTENT_WIDTH + metrics::SPACE_5 + metrics::SPACE_5)
                    .gap(metrics::SPACE_1)
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_3)
                    .child(
                        h_flex()
                            .items_center()
                            .gap(metrics::SPACE_2)
                            .child(
                                Icon::new(IconName::Clock)
                                    .with_size(metrics::ICON_MD)
                                    .text_color(tokens.accent),
                            )
                            .child(
                                div()
                                    .text_size(metrics::FONT_XL)
                                    .font_semibold()
                                    .text_color(tokens.text)
                                    .child(strings.history_title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(metrics::FONT_SM)
                            .text_color(tokens.text_muted)
                            .child(strings.history_intro.clone()),
                    )
                    .when(self.history.loaded && !entries.is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(metrics::FONT_XS)
                                .text_color(tokens.text_muted)
                                .child(history_summary.clone()),
                        )
                    }),
            );
        let footer = h_flex()
            .id("history-footer")
            .test_support()
            .flex_shrink_0()
            .w_full()
            .justify_center()
            .border_t_1()
            .border_color(tokens.border)
            .bg(tokens.chrome)
            .child(
                h_flex()
                    .w_full()
                    .max_w(metrics::SETTINGS_CONTENT_WIDTH + metrics::SPACE_5 + metrics::SPACE_5)
                    .justify_end()
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_3)
                    .child(
                        Button::new("history-refresh")
                            .secondary()
                            .small()
                            .icon(IconName::RefreshCw)
                            .label(strings.history_refresh.clone())
                            .loading(self.history.loading)
                            .disabled(self.history.loading)
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_history(cx))),
                    ),
            );
        let page = v_flex()
            .id("history-page")
            .test_support()
            .size_full()
            .min_h_0()
            .bg(theme::page_background(&self.resolved_appearance, &tokens));
        if !self.history.loaded {
            let content: AnyElement = if let Some(error) = self.history.error.clone() {
                v_flex()
                    .id("history-error")
                    .test_support()
                    .flex_1()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap(metrics::SPACE_2)
                    .child(state_icon(
                        IconName::CircleAlert,
                        tokens.danger,
                        metrics::ICON_XL,
                    ))
                    .child(
                        div()
                            .text_size(metrics::FONT_LG)
                            .font_semibold()
                            .child(strings.history_title.clone()),
                    )
                    .child(
                        div()
                            .max_w(px(440.))
                            .text_center()
                            .text_size(metrics::FONT_MD)
                            .text_color(tokens.text_muted)
                            .child(Strings::fill(&strings.history_error, &[("detail", &error)])),
                    )
                    .child(
                        Button::new("history-retry")
                            .secondary()
                            .small()
                            .label(strings.history_retry.clone())
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_history(cx))),
                    )
                    .into_any_element()
            } else {
                v_flex()
                    .id("history-loading")
                    .test_support()
                    .flex_1()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap(metrics::SPACE_3)
                    .child(loading_spinner(metrics::ICON_LG, tokens.text_muted))
                    .child(
                        div()
                            .text_size(metrics::FONT_MD)
                            .text_color(tokens.text_muted)
                            .child(strings.history_loading.clone()),
                    )
                    .into_any_element()
            };
            return page
                .child(header)
                .child(div().flex_1().min_h_0().w_full().child(content))
                .child(footer)
                .into_any_element();
        }
        if self.history.history.entries.is_empty() {
            let content = v_flex()
                .id("history-empty")
                .test_support()
                .flex_1()
                .size_full()
                .items_center()
                .justify_center()
                .gap(metrics::SPACE_2)
                .px(metrics::SPACE_6)
                .child(state_icon(IconName::Clock, tokens.accent, metrics::ICON_XL))
                .child(
                    div()
                        .text_size(metrics::FONT_LG)
                        .font_semibold()
                        .child(strings.history_empty_title.clone()),
                )
                .child(
                    div()
                        .max_w(px(440.))
                        .text_center()
                        .text_size(metrics::FONT_MD)
                        .text_color(tokens.text_muted)
                        .child(strings.history_empty_body.clone()),
                );
            return page
                .child(header)
                .child(div().flex_1().min_h_0().w_full().child(content))
                .child(footer)
                .into_any_element();
        }
        let mut list = v_flex()
            .id("history-entries")
            .test_support()
            .w_full()
            .max_w(metrics::SETTINGS_CONTENT_WIDTH)
            .gap(metrics::SPACE_2);
        if let Some(error) = &self.history.error {
            list = list.child(history_notice(
                "history-error-banner",
                IconName::CircleAlert,
                tokens.danger,
                error.clone(),
                &tokens,
            ));
        }
        if let Some(error) = &self.history.save_error {
            list = list.child(history_notice(
                "history-save-error",
                IconName::TriangleAlert,
                tokens.warning,
                Strings::fill(&strings.history_save_error, &[("detail", error)]),
                &tokens,
            ));
        }
        let pending = self.history.history.pending_rechecks().len();
        if pending > 0 {
            list = list.child(history_notice(
                "history-reboot-hint",
                IconName::Clock,
                tokens.warning,
                Strings::fill(
                    &strings.history_reboot_pending,
                    &[("count", &pending.to_string())],
                ),
                &tokens,
            ));
        }
        for (index, entry) in entries.iter().enumerate() {
            let summary = summarize_history_entry(entry, strings, offset);
            let (tone_background, tone_foreground) = history_tone_colors(summary.tone, &tokens);
            let icon = match &entry.kind {
                HistoryKind::Uninstall { .. } => IconName::Package,
                HistoryKind::Cleanup { .. } | HistoryKind::Restore { .. } => {
                    IconName::ArchiveRestore
                }
            };
            let mut card = v_flex()
                .id(format!("history-entry-{index}"))
                .test_support()
                .w_full()
                .gap(metrics::SPACE_2)
                .rounded(metrics::RADIUS_MD)
                .border_1()
                .border_color(tokens.border)
                .bg(tokens.raised)
                .px(metrics::SPACE_4)
                .py(metrics::SPACE_3)
                .child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap(metrics::SPACE_3)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(32.))
                                .flex_shrink_0()
                                .rounded(metrics::RADIUS_MD)
                                .bg(tone_background)
                                .child(
                                    Icon::new(icon)
                                        .with_size(metrics::ICON_MD)
                                        .text_color(tone_foreground),
                                ),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(metrics::SPACE_1)
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .gap(metrics::SPACE_2)
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(metrics::FONT_MD)
                                                .font_semibold()
                                                .truncate()
                                                .child(summary.title.clone()),
                                        )
                                        .child(pill(
                                            summary.status.clone(),
                                            tone_background,
                                            tone_foreground,
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(metrics::FONT_XS)
                                        .text_color(tokens.text_muted)
                                        .child(format!("{} · {}", summary.kind, summary.timestamp)),
                                )
                                .child(
                                    div()
                                        .text_size(metrics::FONT_SM)
                                        .child(summary.detail.clone()),
                                ),
                        ),
                );
            for note in &summary.notes {
                card = card.child(
                    div()
                        .pl(px(44.))
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(note.clone()),
                );
            }
            if let Some(backup_id) = summary.restore_backup.clone() {
                let restore_button = Button::new(format!("history-restore-{index}"))
                    .secondary()
                    .small()
                    .icon(IconName::ArchiveRestore)
                    .label(strings.history_restore_action.clone())
                    .tooltip(strings.history_restore_tooltip.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.begin_restore(backup_id.clone(), RestoreOrigin::History, cx);
                    }));
                card = card.child(
                    h_flex()
                        .pl(px(44.))
                        .pt(metrics::SPACE_1)
                        .child(restore_button),
                );
            }
            list = list.child(card);
        }
        let scroll_handle = self.history_scroll.clone();
        let smooth = matches!(self.resolved_appearance.motion, EffectiveMotion::Full);
        let scroll_body = v_flex()
            .id("history-scroll-body")
            .test_support()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(SmoothScroll::new(
                "history-smooth-scroll",
                self.history_scroll.clone(),
                v_flex()
                    .id("history-scroll-area")
                    .size_full()
                    .track_scroll(&scroll_handle)
                    .overflow_y_scroll()
                    .vertical_scrollbar(&scroll_handle)
                    .items_center()
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_5)
                    .child(theme::with_entrance(
                        list,
                        "history-list-entrance",
                        cx,
                        theme::MOTION_FAST,
                        px(4.),
                    )),
                smooth,
            ));
        page.child(header)
            .child(scroll_body)
            .child(footer)
            .into_any_element()
    }

    #[inline(never)]
    pub(crate) fn render_settings_appearance(
        &self,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut panel = v_flex().w_full().gap(metrics::SPACE_5);
        if self.resolved_appearance.high_contrast {
            panel = panel.child(notice_panel(
                NoticeTone::Warning,
                strings.settings_high_contrast.clone(),
                strings.settings_high_contrast_hint.clone(),
                tokens,
            ));
        }
        panel = panel
            .child(settings_group(
                strings.settings_group_theme_colors.clone(),
                strings.settings_group_theme_colors_hint.clone(),
                v_flex()
                    .w_full()
                    .gap(metrics::SPACE_4)
                    .child(self.settings_theme_block(strings, tokens, cx))
                    .child(settings_separator(tokens))
                    .child(self.settings_accent_block(strings, tokens, cx))
                    .child(settings_separator(tokens))
                    .child(self.settings_base_block(strings, tokens, cx))
                    .into_any_element(),
                tokens,
            ))
            .child(settings_group(
                strings.settings_group_window.clone(),
                strings.settings_group_window_hint.clone(),
                self.settings_material_block(strings, tokens, cx),
                tokens,
            ))
            .child(settings_group(
                strings.settings_group_motion.clone(),
                strings.settings_group_motion_hint.clone(),
                self.settings_motion_block(strings, tokens, cx),
                tokens,
            ));
        v_flex()
            .w_full()
            .gap(metrics::SPACE_4)
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .child(
                        div()
                            .text_size(metrics::FONT_LG)
                            .font_semibold()
                            .text_color(tokens.text)
                            .child(strings.settings_appearance.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(metrics::FONT_SM)
                            .text_color(tokens.text_muted)
                            .child(strings.settings_appearance_hint.clone()),
                    ),
            )
            .child(panel)
            .into_any_element()
    }

    #[inline(never)]
    fn settings_theme_block(
        &self,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let appearance = self.settings.appearance();
        let resolved = self.resolved_appearance;
        let high_contrast = resolved.high_contrast;
        let high_contrast_reason = high_contrast.then_some(strings.settings_high_contrast.as_str());
        let theme_value = if resolved.theme.is_dark() {
            strings.theme_dark.clone()
        } else {
            strings.theme_light.clone()
        };
        let theme_current = if appearance.theme == ThemePreference::System {
            format!(
                "{} · {theme_value}",
                theme_preference_label(appearance.theme, strings)
            )
        } else {
            theme_value
        };
        let light_preview =
            settings_preview_palette(self.system_appearance, appearance, ThemePreference::Light);
        let dark_preview =
            settings_preview_palette(self.system_appearance, appearance, ThemePreference::Dark);
        let tile_width = metrics::SETTINGS_THEME_TILE_WIDTH;
        let half_width = px(f32::from(tile_width) / 2.0);
        let light_window = settings_preview_window(light_preview, tile_width).into_any_element();
        let dark_window = settings_preview_window(dark_preview, tile_width).into_any_element();
        let system_window = h_flex()
            .w(tile_width)
            .h_full()
            .child(
                div()
                    .w(half_width)
                    .h_full()
                    .overflow_hidden()
                    .child(settings_preview_window(light_preview, tile_width)),
            )
            .child(
                div()
                    .w(half_width)
                    .h_full()
                    .relative()
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(-f32::from(half_width)))
                            .child(settings_preview_window(dark_preview, tile_width)),
                    ),
            )
            .into_any_element();
        let controls = h_flex()
            .flex_wrap()
            .gap(metrics::SPACE_3)
            .child(settings_preview_tile(
                "settings-theme-light",
                "settings-theme-preview-light",
                strings.theme_light.clone(),
                option_accessibility_label(&strings.theme_light, high_contrast_reason),
                appearance.theme == ThemePreference::Light,
                high_contrast,
                None,
                light_window,
                metrics::SETTINGS_THEME_TILE_WIDTH,
                metrics::SETTINGS_THEME_PREVIEW_HEIGHT,
                tokens,
                settings_choice_handler(cx, |this, window, cx| {
                    this.set_theme_preference(ThemePreference::Light, window, cx);
                }),
            ))
            .child(settings_preview_tile(
                "settings-theme-dark",
                "settings-theme-preview-dark",
                strings.theme_dark.clone(),
                option_accessibility_label(&strings.theme_dark, high_contrast_reason),
                appearance.theme == ThemePreference::Dark,
                high_contrast,
                None,
                dark_window,
                metrics::SETTINGS_THEME_TILE_WIDTH,
                metrics::SETTINGS_THEME_PREVIEW_HEIGHT,
                tokens,
                settings_choice_handler(cx, |this, window, cx| {
                    this.set_theme_preference(ThemePreference::Dark, window, cx);
                }),
            ))
            .child(settings_preview_tile(
                "settings-theme-system",
                "settings-theme-preview-system",
                strings.theme_system.clone(),
                option_accessibility_label(&strings.theme_system, high_contrast_reason),
                appearance.theme == ThemePreference::System,
                high_contrast,
                None,
                system_window,
                metrics::SETTINGS_THEME_TILE_WIDTH,
                metrics::SETTINGS_THEME_PREVIEW_HEIGHT,
                tokens,
                settings_choice_handler(cx, |this, window, cx| {
                    this.set_theme_preference(ThemePreference::System, window, cx);
                }),
            ))
            .into_any_element();
        settings_option_block(
            "settings-theme-current",
            strings.settings_theme.clone(),
            strings.settings_theme_hint.clone(),
            Strings::fill(
                &strings.appearance_current,
                &[("value", theme_current.as_str())],
            ),
            controls,
            tokens,
        )
        .into_any_element()
    }

    #[inline(never)]
    fn settings_base_block(
        &self,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let appearance = self.settings.appearance();
        let high_contrast = self.resolved_appearance.high_contrast;
        let high_contrast_reason = high_contrast.then_some(strings.settings_high_contrast.as_str());
        let mut tiles = h_flex()
            .w_full()
            .flex_wrap()
            .items_start()
            .gap(metrics::SPACE_2);
        for (id, preview_id, preference, label) in [
            (
                "settings-base-neutral",
                "settings-base-preview-neutral",
                BasePalettePreference::Neutral,
                strings.base_palette_neutral.clone(),
            ),
            (
                "settings-base-cool",
                "settings-base-preview-cool",
                BasePalettePreference::Cool,
                strings.base_palette_cool.clone(),
            ),
            (
                "settings-base-warm",
                "settings-base-preview-warm",
                BasePalettePreference::Warm,
                strings.base_palette_warm.clone(),
            ),
            (
                "settings-base-sage",
                "settings-base-preview-sage",
                BasePalettePreference::Sage,
                strings.base_palette_sage.clone(),
            ),
        ] {
            let palette =
                settings_base_preview_palette(self.system_appearance, appearance, preference);
            let seed = theme::color(preference.seed().rgb());
            let preview = settings_base_preview(
                palette,
                seed,
                appearance.surface_pattern,
                metrics::SETTINGS_BASE_TILE_WIDTH,
            )
            .into_any_element();
            tiles = tiles.child(settings_preview_tile(
                id,
                preview_id,
                label.clone(),
                option_accessibility_label(&label, high_contrast_reason),
                appearance.base_palette == preference,
                high_contrast,
                None,
                preview,
                metrics::SETTINGS_BASE_TILE_WIDTH,
                metrics::SETTINGS_BASE_PREVIEW_HEIGHT,
                tokens,
                settings_choice_handler(cx, move |this, window, cx| {
                    this.set_base_palette_preference(preference, window, cx);
                }),
            ));
        }
        let custom_selected = matches!(appearance.base_palette, BasePalettePreference::Custom(_));
        let custom_seed = appearance.base_palette.seed();
        let custom_palette = settings_base_preview_palette(
            self.system_appearance,
            appearance,
            BasePalettePreference::Custom(custom_seed),
        );
        let custom_preview = settings_base_preview(
            custom_palette,
            theme::color(custom_seed.rgb()),
            appearance.surface_pattern,
            metrics::SETTINGS_BASE_TILE_WIDTH,
        )
        .into_any_element();
        tiles = tiles.child(settings_preview_tile(
            "settings-base-custom",
            "settings-base-preview-custom",
            strings.base_palette_custom.clone(),
            option_accessibility_label(&strings.base_palette_custom, high_contrast_reason),
            custom_selected,
            high_contrast,
            Some(IconName::Pipette),
            custom_preview,
            metrics::SETTINGS_BASE_TILE_WIDTH,
            metrics::SETTINGS_BASE_PREVIEW_HEIGHT,
            tokens,
            settings_choice_handler(cx, |this, window, cx| {
                let color = this.settings.base_palette.seed();
                this.set_base_palette_preference(BasePalettePreference::Custom(color), window, cx);
            }),
        ));
        let pattern_chips = h_flex()
            .flex_wrap()
            .gap(metrics::SPACE_2)
            .child(settings_choice_chip(
                "settings-surface-solid",
                strings.surface_pattern_solid.clone(),
                option_accessibility_label(&strings.surface_pattern_solid, high_contrast_reason),
                appearance.surface_pattern == SurfacePattern::Solid,
                high_contrast,
                tokens,
                settings_choice_handler(cx, |this, window, cx| {
                    this.set_surface_pattern_preference(SurfacePattern::Solid, window, cx);
                }),
            ))
            .child(settings_choice_chip(
                "settings-surface-gradient",
                strings.surface_pattern_gradient.clone(),
                option_accessibility_label(&strings.surface_pattern_gradient, high_contrast_reason),
                appearance.surface_pattern == SurfacePattern::Gradient,
                high_contrast,
                tokens,
                settings_choice_handler(cx, |this, window, cx| {
                    this.set_surface_pattern_preference(SurfacePattern::Gradient, window, cx);
                }),
            ));
        let pattern_current = if appearance.surface_pattern == SurfacePattern::Gradient {
            strings.surface_pattern_current_gradient.clone()
        } else {
            strings.surface_pattern_current_solid.clone()
        };
        let controls = v_flex()
            .w_full()
            .gap(metrics::SPACE_3)
            .child(tiles)
            .when(custom_selected && !high_contrast, |this| {
                this.child(settings_color_field(
                    strings.base_palette_custom.clone(),
                    &self.base_picker,
                    strings.base_palette_custom.clone(),
                    tokens,
                ))
            })
            .child(
                v_flex()
                    .w_full()
                    .gap(metrics::SPACE_1)
                    .child(
                        div()
                            .text_size(metrics::FONT_XS)
                            .font_medium()
                            .text_color(tokens.text_muted)
                            .child(strings.settings_surface_pattern.clone()),
                    )
                    .child(pattern_chips)
                    .child(
                        div()
                            .text_size(metrics::FONT_XS)
                            .text_color(tokens.text_muted)
                            .child(pattern_current),
                    ),
            )
            .into_any_element();
        settings_option_block(
            "settings-base-current",
            strings.settings_base_palette.clone(),
            strings.settings_base_palette_hint.clone(),
            Strings::fill(
                &strings.appearance_current,
                &[(
                    "value",
                    base_palette_label(appearance.base_palette, strings).as_str(),
                )],
            ),
            controls,
            tokens,
        )
        .into_any_element()
    }

    #[inline(never)]
    fn settings_accent_block(
        &self,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let appearance = self.settings.appearance();
        let resolved = self.resolved_appearance;
        let high_contrast = resolved.high_contrast;
        let high_contrast_reason = high_contrast.then_some(strings.settings_high_contrast.as_str());
        let preview_system = SystemAppearance {
            high_contrast: None,
            ..self.system_appearance
        };
        let resolve_accent = |accent: AccentPreference| {
            let resolved = AppearanceSettings {
                accent,
                ..appearance
            }
            .resolve(&preview_system);
            (
                theme::color(resolved.palette.accent),
                theme::color(resolved.palette.accent_foreground),
            )
        };
        let mut swatches = h_flex().flex_wrap().items_center().gap(metrics::SPACE_2);
        let (system_fill, system_foreground) = resolve_accent(AccentPreference::System);
        swatches = swatches.child(settings_accent_swatch(
            "settings-accent-system",
            option_accessibility_label(&strings.accent_system, high_contrast_reason),
            appearance.accent == AccentPreference::System,
            high_contrast,
            system_fill,
            system_foreground,
            Some(IconName::Monitor),
            tokens,
            settings_choice_handler(cx, |this, window, cx| {
                this.set_accent_preference(AccentPreference::System, window, cx);
            }),
        ));
        for (id, preset, label) in [
            (
                "settings-accent-blue",
                AccentPreset::Blue,
                strings.accent_blue.clone(),
            ),
            (
                "settings-accent-teal",
                AccentPreset::Teal,
                strings.accent_teal.clone(),
            ),
            (
                "settings-accent-violet",
                AccentPreset::Violet,
                strings.accent_violet.clone(),
            ),
            (
                "settings-accent-amber",
                AccentPreset::Amber,
                strings.accent_amber.clone(),
            ),
            (
                "settings-accent-rose",
                AccentPreset::Rose,
                strings.accent_rose.clone(),
            ),
        ] {
            let (fill, foreground) = resolve_accent(AccentPreference::Preset(preset));
            swatches = swatches.child(settings_accent_swatch(
                id,
                option_accessibility_label(&label, high_contrast_reason),
                appearance.accent == AccentPreference::Preset(preset),
                high_contrast,
                fill,
                foreground,
                None,
                tokens,
                settings_choice_handler(cx, move |this, window, cx| {
                    this.set_accent_preference(AccentPreference::Preset(preset), window, cx);
                }),
            ));
        }
        let custom_seed = appearance.accent.seed(self.system_appearance.accent);
        let (custom_fill, custom_foreground) =
            resolve_accent(AccentPreference::Custom(custom_seed));
        let custom_selected = matches!(appearance.accent, AccentPreference::Custom(_));
        swatches = swatches.child(settings_accent_swatch(
            "settings-accent-custom",
            option_accessibility_label(&strings.accent_custom, high_contrast_reason),
            custom_selected,
            high_contrast,
            custom_fill,
            custom_foreground,
            Some(IconName::Pipette),
            tokens,
            settings_choice_handler(cx, |this, window, cx| {
                let color = this.settings.accent.seed(this.system_appearance.accent);
                this.set_accent_preference(AccentPreference::Custom(color), window, cx);
            }),
        ));
        let controls = v_flex()
            .w_full()
            .gap(metrics::SPACE_3)
            .child(swatches)
            .when(custom_selected && !high_contrast, |this| {
                this.child(settings_color_field(
                    strings.accent_custom.clone(),
                    &self.accent_picker,
                    strings.accent_custom.clone(),
                    tokens,
                ))
            })
            .into_any_element();
        let actual_accent = resolved.resolved_accent.to_string();
        let accent_template = if resolved.accent_adjusted {
            &strings.accent_derived
        } else {
            &strings.accent_applied
        };
        let accent_detail = Strings::fill(accent_template, &[("color", actual_accent.as_str())]);
        let accent_current = format!(
            "{} · {}",
            accent_preference_label(appearance.accent, strings),
            accent_detail
        );
        settings_option_block(
            "settings-accent-current",
            strings.settings_accent.clone(),
            strings.settings_accent_hint.clone(),
            Strings::fill(
                &strings.appearance_current,
                &[("value", accent_current.as_str())],
            ),
            controls,
            tokens,
        )
        .into_any_element()
    }

    #[inline(never)]
    fn settings_material_block(
        &self,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let appearance = self.settings.appearance();
        let resolved = self.resolved_appearance;
        let high_contrast = resolved.high_contrast;
        let high_contrast_reason = high_contrast.then_some(strings.settings_high_contrast.as_str());
        let acrylic_reason =
            material_unavailable_reason(&self.system_appearance, WindowMaterialPreference::Acrylic);
        let mica_reason =
            material_unavailable_reason(&self.system_appearance, WindowMaterialPreference::Mica);
        let mica_alt_reason =
            material_unavailable_reason(&self.system_appearance, WindowMaterialPreference::MicaAlt);
        let acrylic_reason_text = acrylic_reason
            .map(|reason| material_reason_label(reason, strings))
            .unwrap_or_default();
        let mica_reason_text = mica_reason
            .map(|reason| material_reason_label(reason, strings))
            .unwrap_or_default();
        let mica_alt_reason_text = mica_alt_reason
            .map(|reason| material_reason_label(reason, strings))
            .unwrap_or_default();
        let acrylic_reader = if high_contrast {
            high_contrast_reason
        } else {
            acrylic_reason.map(|_| acrylic_reason_text.as_str())
        };
        let mica_reader = if high_contrast {
            high_contrast_reason
        } else {
            mica_reason.map(|_| mica_reason_text.as_str())
        };
        let mica_alt_reader = if high_contrast {
            high_contrast_reason
        } else {
            mica_alt_reason.map(|_| mica_alt_reason_text.as_str())
        };
        let controls = h_flex()
            .flex_wrap()
            .gap(metrics::SPACE_2)
            .child(settings_choice_chip(
                "settings-material-system",
                strings.material_system.clone(),
                option_accessibility_label(&strings.material_system, high_contrast_reason),
                appearance.material == WindowMaterialPreference::System,
                high_contrast,
                tokens,
                settings_choice_handler(cx, |this, window, cx| {
                    this.set_material_preference(WindowMaterialPreference::System, window, cx);
                }),
            ))
            .child(settings_choice_chip(
                "settings-material-solid",
                strings.material_solid.clone(),
                option_accessibility_label(&strings.material_solid, high_contrast_reason),
                appearance.material == WindowMaterialPreference::Solid,
                high_contrast,
                tokens,
                settings_choice_handler(cx, |this, window, cx| {
                    this.set_material_preference(WindowMaterialPreference::Solid, window, cx);
                }),
            ))
            .child(settings_choice_chip(
                "settings-material-acrylic",
                strings.material_acrylic.clone(),
                option_accessibility_label(&strings.material_acrylic, acrylic_reader),
                appearance.material == WindowMaterialPreference::Acrylic,
                high_contrast || acrylic_reason.is_some(),
                tokens,
                settings_choice_handler(cx, |this, window, cx| {
                    this.set_material_preference(WindowMaterialPreference::Acrylic, window, cx);
                }),
            ))
            .child(settings_choice_chip(
                "settings-material-mica",
                strings.material_mica.clone(),
                option_accessibility_label(&strings.material_mica, mica_reader),
                appearance.material == WindowMaterialPreference::Mica,
                high_contrast || mica_reason.is_some(),
                tokens,
                settings_choice_handler(cx, |this, window, cx| {
                    this.set_material_preference(WindowMaterialPreference::Mica, window, cx);
                }),
            ))
            .child(settings_choice_chip(
                "settings-material-mica-alt",
                strings.material_mica_alt.clone(),
                option_accessibility_label(&strings.material_mica_alt, mica_alt_reader),
                appearance.material == WindowMaterialPreference::MicaAlt,
                high_contrast || mica_alt_reason.is_some(),
                tokens,
                settings_choice_handler(cx, |this, window, cx| {
                    this.set_material_preference(WindowMaterialPreference::MicaAlt, window, cx);
                }),
            ))
            .into_any_element();
        let mut material_current = match resolved.material {
            EffectiveWindowMaterial::Acrylic => strings.material_current_acrylic.clone(),
            EffectiveWindowMaterial::Mica => strings.material_current_mica.clone(),
            EffectiveWindowMaterial::MicaAlt => strings.material_current_mica_alt.clone(),
            EffectiveWindowMaterial::Solid => strings.material_current_solid.clone(),
        };
        if resolved.material_fallback.is_some()
            && let Some(reason) = resolved.material_fallback
        {
            material_current.push(' ');
            material_current.push_str(&material_reason_label(reason, strings));
        }
        let mut block = v_flex().w_full().gap(metrics::SPACE_2);
        block = block.child(settings_option_block(
            "settings-material-current",
            strings.settings_material.clone(),
            strings.settings_material_hint.clone(),
            material_current,
            controls,
            tokens,
        ));
        let mut unavailable = Vec::new();
        if let Some(reason) = acrylic_reader {
            unavailable.push((strings.material_acrylic.clone(), reason));
        }
        if let Some(reason) = mica_reader {
            unavailable.push((strings.material_mica.clone(), reason));
        }
        if let Some(reason) = mica_alt_reader {
            unavailable.push((strings.material_mica_alt.clone(), reason));
        }
        for (label, reason) in unavailable {
            block = block.child(
                div()
                    .id("settings-material-unavailable")
                    .test_support()
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
                    .child(format!("{label}: {reason}")),
            );
        }
        block.into_any_element()
    }

    #[inline(never)]
    fn settings_motion_block(
        &self,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let appearance = self.settings.appearance();
        let resolved = self.resolved_appearance;
        let controls = h_flex()
            .flex_wrap()
            .gap(metrics::SPACE_2)
            .child(settings_choice_chip(
                "settings-motion-system",
                strings.motion_system.clone(),
                strings.motion_system.clone(),
                appearance.motion == MotionPreference::System,
                false,
                tokens,
                settings_choice_handler(cx, |this, window, cx| {
                    this.set_motion_preference(MotionPreference::System, window, cx);
                }),
            ))
            .child(settings_choice_chip(
                "settings-motion-full",
                strings.motion_full.clone(),
                strings.motion_full.clone(),
                appearance.motion == MotionPreference::Full,
                false,
                tokens,
                settings_choice_handler(cx, |this, window, cx| {
                    this.set_motion_preference(MotionPreference::Full, window, cx);
                }),
            ))
            .child(settings_choice_chip(
                "settings-motion-reduced",
                strings.motion_reduced.clone(),
                strings.motion_reduced.clone(),
                appearance.motion == MotionPreference::Reduced,
                false,
                tokens,
                settings_choice_handler(cx, |this, window, cx| {
                    this.set_motion_preference(MotionPreference::Reduced, window, cx);
                }),
            ))
            .child(settings_choice_chip(
                "settings-motion-off",
                strings.motion_off.clone(),
                strings.motion_off.clone(),
                appearance.motion == MotionPreference::Off,
                false,
                tokens,
                settings_choice_handler(cx, |this, window, cx| {
                    this.set_motion_preference(MotionPreference::Off, window, cx);
                }),
            ))
            .into_any_element();
        let effective_motion = match resolved.motion {
            EffectiveMotion::Full => &strings.motion_full,
            EffectiveMotion::Reduced => &strings.motion_reduced,
            EffectiveMotion::Off => &strings.motion_off,
        };
        let motion_hint = match resolved.motion {
            EffectiveMotion::Full => &strings.motion_full_hint,
            EffectiveMotion::Reduced => &strings.motion_reduced_hint,
            EffectiveMotion::Off => &strings.motion_off_hint,
        };
        let motion_preference = motion_preference_label(appearance.motion, strings);
        let motion_value = if motion_preference.as_str() == effective_motion.as_str() {
            effective_motion.clone()
        } else {
            format!("{motion_preference} · {effective_motion}")
        };
        let motion_current = Strings::fill(
            &strings.appearance_current,
            &[("value", motion_value.as_str())],
        );
        let motion_block_hint = format!("{motion_hint} {}", strings.settings_motion_hint);
        settings_option_block(
            "settings-motion-current",
            strings.settings_motion.clone(),
            motion_block_hint,
            motion_current,
            controls,
            tokens,
        )
        .into_any_element()
    }

    #[inline(never)]
    pub(crate) fn render_settings_footer(
        &self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .w_full()
            .items_center()
            .justify_end()
            .gap(metrics::SPACE_2)
            .flex_wrap()
            .child(
                Button::new("settings-reset-appearance")
                    .secondary()
                    .small()
                    .icon(IconName::RefreshCw)
                    .label(strings.settings_reset_appearance.clone())
                    .tooltip(strings.settings_reset_appearance_hint.clone())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.reset_appearance(window, cx);
                    })),
            )
            .child(
                Button::new("settings-reset")
                    .secondary()
                    .small()
                    .label(strings.settings_reset.clone())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.reset_settings(window, cx);
                    })),
            )
            .into_any_element()
    }
    #[allow(clippy::too_many_arguments)]
    fn render_ownership_lookup_modal(
        &self,
        input: &Entity<InputState>,
        window_filter: &Entity<InputState>,
        error: Option<&str>,
        busy: bool,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = crate::locator::render_locator_lookup_body(
            input,
            window_filter,
            self.owner_windows.as_ref(),
            error,
            busy,
            strings,
            tokens,
            cx,
        );
        let footer = h_flex()
            .gap(metrics::SPACE_2)
            .child(
                Button::new("owner-dialog-cancel")
                    .secondary()
                    .small()
                    .label(strings.uninstall_cancel.clone())
                    .on_click(cx.listener(|this, _, window, cx| this.close_modal(window, cx))),
            )
            .into_any_element();
        modal_frame(
            strings.owner_dialog_title.clone(),
            IconName::Inspector,
            tokens.accent,
            tokens,
            true,
            strings.close.clone(),
            self.scroll_body(body, tokens),
            footer,
            cx,
        )
    }

    fn render_ownership_result_modal(
        &self,
        lookup: &OwnershipLookup,
        notice: Option<&str>,
        reveal_error: Option<&str>,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = crate::locator::render_locator_result_body(
            lookup,
            notice,
            reveal_error,
            strings,
            tokens,
            cx,
        );
        let footer = h_flex()
            .w_full()
            .justify_between()
            .gap(metrics::SPACE_2)
            .child(
                Button::new("owner-pick-again")
                    .secondary()
                    .small()
                    .icon(IconName::Inspector)
                    .label(strings.owner_pick_again.clone())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.start_window_picker(window, cx);
                    })),
            )
            .child(
                h_flex()
                    .gap(metrics::SPACE_2)
                    .child(
                        Button::new("owner-back")
                            .secondary()
                            .small()
                            .label(strings.owner_back.clone())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_ownership_dialog(window, cx);
                            })),
                    )
                    .child(
                        Button::new("owner-result-close")
                            .primary()
                            .small()
                            .label(strings.close.clone())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                            ),
                    ),
            )
            .into_any_element();
        modal_frame(
            strings.owner_result_title.clone(),
            IconName::Inspector,
            tokens.accent,
            tokens,
            true,
            strings.close.clone(),
            self.scroll_body(body, tokens),
            footer,
            cx,
        )
    }

    fn render_uninstall_confirm(
        &self,
        app: &InstalledApp,
        mode: UninstallMode,
        plan: Result<&UninstallPlan, &String>,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono_font = cx.theme().mono_font_family.clone();
        let silent_available = supports_silent_uninstall(app);
        let mode_hint = match mode {
            UninstallMode::Interactive => strings.uninstall_mode_interactive_hint.clone(),
            UninstallMode::Silent => strings.uninstall_mode_silent_hint.clone(),
        };
        let mut plan_section = v_flex().w_full().gap(metrics::SPACE_2).child(
            div()
                .text_size(metrics::FONT_XS)
                .font_semibold()
                .text_color(tokens.text_muted)
                .child(strings.uninstall_plan_label.clone()),
        );
        let confirm_enabled = match plan {
            Ok(plan) => {
                plan_section = plan_section
                    .child(
                        div()
                            .w_full()
                            .rounded(metrics::RADIUS_SM)
                            .bg(tokens.muted)
                            .px(metrics::SPACE_3)
                            .py(metrics::SPACE_2)
                            .font_family(mono_font)
                            .text_size(metrics::FONT_SM)
                            .child(describe_uninstall_command(plan)),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(metrics::SPACE_1)
                            .child(
                                Icon::new(if plan.requires_elevation {
                                    IconName::ShieldCheck
                                } else {
                                    IconName::Info
                                })
                                .with_size(metrics::ICON_SM)
                                .text_color(tokens.text_muted),
                            )
                            .child(
                                div()
                                    .text_size(metrics::FONT_XS)
                                    .text_color(tokens.text_muted)
                                    .child(if plan.requires_elevation {
                                        strings.uninstall_elevation_required.clone()
                                    } else {
                                        strings.uninstall_elevation_not_required.clone()
                                    }),
                            ),
                    );
                true
            }
            Err(error) => {
                plan_section = plan_section.child(
                    div()
                        .text_size(metrics::FONT_SM)
                        .text_color(tokens.danger)
                        .child(Strings::fill(
                            &strings.uninstall_plan_error,
                            &[("detail", error.as_str())],
                        )),
                );
                false
            }
        };
        let interactive_selected = mode == UninstallMode::Interactive;
        let silent_selected = mode == UninstallMode::Silent;
        let interactive_button = if interactive_selected {
            Button::new("uninstall-mode-interactive")
                .primary()
                .small()
                .label(strings.uninstall_mode_interactive.clone())
        } else {
            Button::new("uninstall-mode-interactive")
                .secondary()
                .small()
                .label(strings.uninstall_mode_interactive.clone())
        }
        .on_click(cx.listener(|this, _, _, cx| {
            this.set_uninstall_mode(UninstallMode::Interactive, cx);
        }));
        let silent_button = if silent_selected {
            Button::new("uninstall-mode-silent")
                .primary()
                .small()
                .label(strings.uninstall_mode_silent.clone())
        } else {
            Button::new("uninstall-mode-silent")
                .secondary()
                .small()
                .label(strings.uninstall_mode_silent.clone())
        }
        .disabled(!silent_available)
        .on_click(cx.listener(|this, _, _, cx| {
            this.set_uninstall_mode(UninstallMode::Silent, cx);
        }));
        let body = v_flex()
            .w_full()
            .gap(metrics::SPACE_3)
            .child(
                div()
                    .text_size(metrics::FONT_MD)
                    .text_color(tokens.text_muted)
                    .child(strings.uninstall_dialog_intro.clone()),
            )
            .child(uninstall_guide_step(
                "uninstall-guide-vendor",
                "1",
                strings.uninstall_guide_vendor_title.clone(),
                strings.uninstall_guide_vendor_body.clone(),
                tokens,
            ))
            .child(uninstall_guide_step(
                "uninstall-guide-unis",
                "2",
                strings.uninstall_guide_unis_title.clone(),
                strings.uninstall_guide_unis_body.clone(),
                tokens,
            ))
            .child(
                v_flex()
                    .w_full()
                    .gap(metrics::SPACE_2)
                    .child(
                        h_flex()
                            .gap(metrics::SPACE_2)
                            .child(interactive_button)
                            .child(silent_button),
                    )
                    .child(
                        div()
                            .text_size(metrics::FONT_XS)
                            .text_color(tokens.text_muted)
                            .child(mode_hint),
                    )
                    .when(!silent_available, |this| {
                        this.child(
                            div()
                                .text_size(metrics::FONT_XS)
                                .text_color(tokens.text_muted)
                                .child(strings.uninstall_silent_unavailable.clone()),
                        )
                    }),
            )
            .child(plan_section);
        let footer = h_flex()
            .gap(metrics::SPACE_2)
            .child(
                action_button(
                    "uninstall-cancel",
                    strings.uninstall_cancel.clone(),
                    ActionTone::Secondary,
                )
                .on_click(cx.listener(|this, _, window, cx| this.close_modal(window, cx))),
            )
            .child(
                action_button(
                    "uninstall-confirm",
                    strings.uninstall_confirm.clone(),
                    ActionTone::Danger,
                )
                .disabled(!confirm_enabled)
                .on_click(cx.listener(|this, _, window, cx| this.confirm_uninstall(window, cx))),
            )
            .into_any_element();
        modal_frame(
            Strings::fill(&strings.uninstall_dialog_title, &[("app", &app.name)]),
            IconName::Broom,
            tokens.warning,
            tokens,
            true,
            strings.close.clone(),
            self.scroll_body(body.into_any_element(), tokens),
            footer,
            cx,
        )
    }

    fn render_notice_modal(
        &self,
        tone: NoticeTone,
        title: &str,
        body: &str,
        show_backups: bool,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (icon, color) = notice_presentation(tone, tokens);
        let content =
            notice_panel(tone, title.to_string(), body.to_string(), tokens).into_any_element();
        let footer = h_flex()
            .gap(metrics::SPACE_2)
            .when(show_backups, |this| {
                this.child(
                    action_button(
                        "notice-view-backups",
                        strings.view_backups.clone(),
                        ActionTone::Secondary,
                    )
                    .icon(IconName::ArchiveRestore)
                    .on_click(cx.listener(|this, _, window, cx| this.open_backups(window, cx))),
                )
            })
            .child(
                action_button("modal-ok", strings.close.clone(), ActionTone::Primary)
                    .on_click(cx.listener(|this, _, window, cx| this.close_modal(window, cx))),
            )
            .into_any_element();
        modal_frame(
            title.to_string(),
            icon,
            color,
            tokens,
            true,
            strings.close.clone(),
            self.scroll_body(content, tokens),
            footer,
            cx,
        )
    }

    pub(crate) fn render_leftover_alerts(
        &self,
        app_name: &str,
        reboot_required: bool,
        rescan: &LeftoverRescan,
        cleanup: &CleanupState,
        strings: &'static Strings,
        tokens: &theme::Tokens,
    ) -> Vec<AnyElement> {
        let mut alerts = Vec::new();
        if matches!(rescan, LeftoverRescan::AfterUninstall { .. }) {
            alerts.push(
                h_flex()
                    .id("leftover-after-uninstall-guide")
                    .test_support()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.accent)
                    .bg(tokens.muted)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::CircleCheck)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.success),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::FONT_SM)
                            .text_color(tokens.text)
                            .child(Strings::fill(
                                &strings.leftover_after_uninstall_notice,
                                &[("app", app_name)],
                            )),
                    )
                    .into_any_element(),
            );
        }
        if matches!(rescan, LeftoverRescan::AfterUninstall { .. })
            && let Some(receipt) = &self.uninstall_receipt
        {
            alerts.push(render_receipt(
                "leftover-uninstall-receipt",
                receipt,
                strings,
                tokens,
            ));
        }
        if reboot_required {
            alerts.push(
                h_flex()
                    .id("leftover-reboot-warning")
                    .test_support()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.warning)
                    .bg(tokens.muted)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::FONT_SM)
                            .child(Strings::fill(
                                &strings.uninstall_result_body_reboot_short,
                                &[("app", app_name)],
                            )),
                    )
                    .into_any_element(),
            );
        }
        if let CleanupState::Failed(error) = cleanup {
            alerts.push(
                h_flex()
                    .id("leftover-cleanup-error")
                    .test_support()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.danger)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.danger),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::FONT_SM)
                            .text_color(tokens.danger)
                            .child(leftover_cleanup_failure_text(error, strings)),
                    )
                    .into_any_element(),
            );
        }
        if let CleanupState::RescanFailed(error) = cleanup {
            alerts.push(
                h_flex()
                    .id("leftover-rescan-error")
                    .test_support()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.danger)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.danger),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::FONT_SM)
                            .text_color(tokens.danger)
                            .child(Strings::fill(
                                &strings.leftover_rescan_failed_alert,
                                &[("detail", error)],
                            )),
                    )
                    .into_any_element(),
            );
        }
        if let CleanupState::RefreshFailed(error) = cleanup {
            alerts.push(
                h_flex()
                    .id("leftover-refresh-error")
                    .test_support()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.danger)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.danger),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::FONT_SM)
                            .text_color(tokens.danger)
                            .child(Strings::fill(
                                &strings.leftover_refresh_failed_alert,
                                &[("detail", error)],
                            )),
                    )
                    .into_any_element(),
            );
        }
        if let CleanupState::ScanCancelled(phase) = cleanup {
            let phase = scan_phase_label(strings, *phase);
            alerts.push(
                h_flex()
                    .id("leftover-scan-cancelled")
                    .test_support()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.warning)
                    .bg(tokens.muted)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::Info)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::FONT_SM)
                            .text_color(tokens.text)
                            .child(Strings::fill(
                                &strings.scan_cancelled_previous_alert,
                                &[("phase", &phase)],
                            )),
                    )
                    .into_any_element(),
            );
        }
        if let CleanupState::Cancelled(cancellation) = cleanup {
            let incomplete = !cancellation.rolled_back;
            let color = if incomplete {
                tokens.danger
            } else {
                tokens.warning
            };
            let icon = if incomplete {
                IconName::OctagonAlert
            } else {
                IconName::TriangleAlert
            };
            alerts.push(
                v_flex()
                    .id("leftover-cleanup-cancelled")
                    .test_support()
                    .gap(metrics::SPACE_1)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(color)
                    .bg(tokens.muted)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        h_flex()
                            .items_center()
                            .gap(metrics::SPACE_2)
                            .child(
                                Icon::new(icon)
                                    .with_size(metrics::ICON_SM)
                                    .text_color(color),
                            )
                            .child(
                                div()
                                    .text_size(metrics::FONT_SM)
                                    .font_semibold()
                                    .text_color(color)
                                    .child(strings.leftover_cleanup_cancelled_title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(metrics::FONT_SM)
                            .text_color(tokens.text)
                            .child(cleanup_cancelled_message(cancellation, strings)),
                    )
                    .into_any_element(),
            );
        }
        alerts
    }

    #[allow(clippy::too_many_arguments)]
    fn render_leftovers_modal(
        &self,
        view: &Entity<LeftoverPreviewView>,
        app_name: &str,
        reboot_required: bool,
        rescan: &LeftoverRescan,
        cleanup: &CleanupState,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let summary = view.read(cx).summary();
        let alerts = self.render_leftover_alerts(
            app_name,
            reboot_required,
            rescan,
            cleanup,
            strings,
            tokens,
        );
        let footer = h_flex()
            .gap(metrics::SPACE_2)
            .child(
                action_button(
                    "leftover-done",
                    strings.leftover_cleanup_done.clone(),
                    ActionTone::Secondary,
                )
                .on_click(cx.listener(|this, _, window, cx| this.close_modal(window, cx))),
            )
            .child(
                action_button(
                    "leftover-rescan",
                    strings.leftover_refresh_action.clone(),
                    ActionTone::Secondary,
                )
                .icon(IconName::RefreshCw)
                .tooltip(strings.leftover_refresh_tooltip.clone())
                .on_click(
                    cx.listener(|this, _, window, cx| this.request_leftover_rescan(window, cx)),
                ),
            )
            .child(
                action_button(
                    "clean-leftovers",
                    strings.leftover_cleanup_action.clone(),
                    ActionTone::Warning,
                )
                .disabled(summary.selected_count == 0)
                .on_click(cx.listener(|this, _, window, cx| this.request_cleanup(window, cx))),
            )
            .into_any_element();
        let body = v_flex()
            .id("leftover-modal-body")
            .test_support()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_4)
            .gap(metrics::SPACE_3)
            .children(alerts)
            .child(
                v_flex()
                    .id("leftover-preview-host")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(view.clone()),
            )
            .into_any_element();
        modal_frame(
            if matches!(rescan, LeftoverRescan::Global) {
                strings.leftover_heading_global.clone()
            } else {
                Strings::fill(&strings.leftover_heading, &[("app", app_name)])
            },
            IconName::ScanSearch,
            tokens.accent,
            tokens,
            true,
            strings.close.clone(),
            body,
            footer,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_cleanup_confirm(
        &self,
        view: &Entity<LeftoverPreviewView>,
        app_name: &str,
        reboot_required: bool,
        mode: CleanupMode,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono_font = cx.theme().mono_font_family.clone();
        let permanent = mode == CleanupMode::Permanent;
        let session = view.read(cx).session();
        let summary = session.summary();
        let selected_targets: Vec<String> = session
            .preview()
            .items
            .iter()
            .filter(|item| session.selection().is_selected(&item.key()))
            .take(5)
            .map(|item| target_label(&item.target))
            .collect();
        let remaining = summary
            .selected_count
            .saturating_sub(selected_targets.len());
        let mut body = v_flex()
            .w_full()
            .gap(metrics::SPACE_3)
            .child(
                div()
                    .text_size(metrics::FONT_MD)
                    .text_color(tokens.text)
                    .child(Strings::fill(
                        if permanent {
                            &strings.leftover_cleanup_permanent_body
                        } else {
                            &strings.leftover_cleanup_confirm_body
                        },
                        &[
                            ("count", &summary.selected_count.to_string()),
                            ("size", &format_size_bytes(summary.selected_bytes)),
                        ],
                    )),
            )
            .child(
                div()
                    .text_size(metrics::FONT_SM)
                    .text_color(tokens.text_muted)
                    .child(Strings::fill(
                        &strings.leftover_cleanup_confirm_breakdown,
                        &[
                            ("recommended", &summary.selected_safe.to_string()),
                            ("needs_decision", &summary.selected_review.to_string()),
                        ],
                    )),
            );
        body = body.child(
            Checkbox::new("leftover-cleanup-backup")
                .label(strings.leftover_cleanup_backup_option.clone())
                .checked(!permanent)
                .on_click(cx.listener(|this, checked, _window, cx| {
                    this.set_cleanup_mode(*checked, cx);
                })),
        );
        if reboot_required {
            body = body.child(
                h_flex()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.warning)
                    .bg(tokens.muted)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::FONT_SM)
                            .child(Strings::fill(
                                &strings.uninstall_result_body_reboot_short,
                                &[("app", app_name)],
                            )),
                    ),
            );
        }
        if !selected_targets.is_empty() {
            let mut targets = v_flex()
                .w_full()
                .gap(metrics::SPACE_1)
                .rounded(metrics::RADIUS_MD)
                .border_1()
                .border_color(tokens.border)
                .bg(tokens.muted)
                .px(metrics::SPACE_3)
                .py(metrics::SPACE_2);
            for target in selected_targets {
                targets = targets.child(
                    div()
                        .w_full()
                        .font_family(mono_font.clone())
                        .text_size(metrics::FONT_SM)
                        .truncate()
                        .child(target),
                );
            }
            if remaining > 0 {
                targets = targets.child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(Strings::fill(
                            &strings.leftover_cleanup_more,
                            &[("count", &remaining.to_string())],
                        )),
                );
            }
            body = body.child(targets);
        }
        let (hint_icon, hint_color, hint_text) = if permanent {
            (
                IconName::OctagonAlert,
                tokens.danger,
                strings.leftover_cleanup_permanent_warning.clone(),
            )
        } else {
            (
                IconName::ShieldCheck,
                tokens.accent,
                strings.leftover_cleanup_confirm_backup_hint.clone(),
            )
        };
        body = body.child(
            h_flex()
                .id("leftover-cleanup-backup-hint")
                .test_support()
                .items_start()
                .gap(metrics::SPACE_2)
                .rounded(metrics::RADIUS_MD)
                .border_1()
                .border_color(if permanent {
                    tokens.danger
                } else {
                    tokens.border
                })
                .px(metrics::SPACE_3)
                .py(metrics::SPACE_2)
                .child(
                    Icon::new(hint_icon)
                        .with_size(metrics::ICON_SM)
                        .text_color(hint_color),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(metrics::FONT_SM)
                        .text_color(if permanent {
                            tokens.danger
                        } else {
                            tokens.text_muted
                        })
                        .child(hint_text),
                ),
        );
        let footer = h_flex()
            .gap(metrics::SPACE_2)
            .child(
                action_button(
                    "leftover-cleanup-back",
                    strings.leftover_cleanup_back.clone(),
                    ActionTone::Secondary,
                )
                .on_click(cx.listener(|this, _, _, cx| this.cancel_cleanup(cx))),
            )
            .child(
                action_button(
                    "leftover-cleanup-confirm",
                    if permanent {
                        strings.leftover_cleanup_permanent_action.clone()
                    } else {
                        strings.leftover_cleanup_confirm_action.clone()
                    },
                    if permanent {
                        ActionTone::Danger
                    } else {
                        ActionTone::Warning
                    },
                )
                .on_click(cx.listener(|this, _, window, cx| this.confirm_cleanup(window, cx))),
            )
            .into_any_element();
        modal_frame(
            strings.leftover_cleanup_confirm_title.clone(),
            if permanent {
                IconName::OctagonAlert
            } else {
                IconName::TriangleAlert
            },
            if permanent {
                tokens.danger
            } else {
                tokens.warning
            },
            tokens,
            true,
            strings.close.clone(),
            self.scroll_body(body.into_any_element(), tokens),
            footer,
            cx,
        )
    }

    fn render_slim_confirm(
        &self,
        app_name: &str,
        plan: &SlimmingPlan,
        mode: CleanupMode,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono_font = cx.theme().mono_font_family.clone();
        let permanent = mode == CleanupMode::Permanent;
        let selected: Vec<_> = plan
            .items
            .iter()
            .filter(|item| item.selected && item.blocked_reason.is_none())
            .collect();
        let count = selected.len();
        let size = format_size_bytes(selected.iter().map(|item| item.size_bytes).sum());
        let protected = plan.protected_user_data_skipped;
        let config_kept = plan
            .items
            .iter()
            .filter(|item| item.category == SemanticCategory::Config && !item.selected)
            .count();
        let mut body = v_flex()
            .id("slim-confirm-body")
            .test_support()
            .w_full()
            .gap(metrics::SPACE_3)
            .child(
                div()
                    .text_size(metrics::FONT_MD)
                    .text_color(tokens.text)
                    .child(Strings::fill(
                        if permanent {
                            &strings.details_slim_confirm_permanent_body
                        } else {
                            &strings.details_slim_confirm_body
                        },
                        &[("count", &count.to_string()), ("size", &size)],
                    )),
            );
        if protected > 0 {
            body = body.child(
                div()
                    .text_size(metrics::FONT_SM)
                    .text_color(tokens.text_muted)
                    .child(Strings::fill(
                        &strings.details_slim_confirm_protected,
                        &[("count", &protected.to_string())],
                    )),
            );
        }
        if config_kept > 0 {
            body = body.child(
                div()
                    .text_size(metrics::FONT_SM)
                    .text_color(tokens.text_muted)
                    .child(Strings::fill(
                        &strings.details_slim_confirm_config_kept,
                        &[("count", &config_kept.to_string())],
                    )),
            );
        }
        let listed: Vec<String> = selected
            .iter()
            .take(5)
            .map(|item| item.path.clone())
            .collect();
        if !listed.is_empty() {
            let mut targets = v_flex()
                .w_full()
                .gap(metrics::SPACE_1)
                .rounded(metrics::RADIUS_MD)
                .border_1()
                .border_color(tokens.border)
                .bg(tokens.muted)
                .px(metrics::SPACE_3)
                .py(metrics::SPACE_2);
            for target in listed {
                targets = targets.child(
                    div()
                        .w_full()
                        .font_family(mono_font.clone())
                        .text_size(metrics::FONT_SM)
                        .truncate()
                        .child(target),
                );
            }
            let remaining = count.saturating_sub(5);
            if remaining > 0 {
                targets = targets.child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(Strings::fill(
                            &strings.leftover_cleanup_more,
                            &[("count", &remaining.to_string())],
                        )),
                );
            }
            body = body.child(targets);
        }
        body = body.child(
            Checkbox::new("slim-cleanup-backup")
                .label(strings.leftover_cleanup_backup_option.clone())
                .checked(!permanent)
                .on_click(cx.listener(|this, checked, _window, cx| {
                    this.set_cleanup_mode(*checked, cx);
                })),
        );
        let (hint_icon, hint_color, hint_text) = if permanent {
            (
                IconName::OctagonAlert,
                tokens.danger,
                strings.leftover_cleanup_permanent_warning.clone(),
            )
        } else {
            (
                IconName::ShieldCheck,
                tokens.accent,
                strings.leftover_cleanup_confirm_backup_hint.clone(),
            )
        };
        body = body.child(
            h_flex()
                .id("slim-cleanup-backup-hint")
                .test_support()
                .items_start()
                .gap(metrics::SPACE_2)
                .rounded(metrics::RADIUS_MD)
                .border_1()
                .border_color(if permanent {
                    tokens.danger
                } else {
                    tokens.border
                })
                .px(metrics::SPACE_3)
                .py(metrics::SPACE_2)
                .child(
                    Icon::new(hint_icon)
                        .with_size(metrics::ICON_SM)
                        .text_color(hint_color),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(metrics::FONT_SM)
                        .text_color(if permanent {
                            tokens.danger
                        } else {
                            tokens.text_muted
                        })
                        .child(hint_text),
                ),
        );
        let footer = h_flex()
            .gap(metrics::SPACE_2)
            .child(
                action_button(
                    "slim-cleanup-cancel",
                    strings.details_slim_confirm_cancel.clone(),
                    ActionTone::Secondary,
                )
                .on_click(cx.listener(|this, _, window, cx| this.cancel_slim_cleanup(window, cx))),
            )
            .child(
                action_button(
                    "slim-cleanup-confirm",
                    if permanent {
                        strings.leftover_cleanup_permanent_action.clone()
                    } else {
                        strings.leftover_cleanup_confirm_action.clone()
                    },
                    if permanent {
                        ActionTone::Danger
                    } else {
                        ActionTone::Warning
                    },
                )
                .on_click(cx.listener(|this, _, window, cx| this.confirm_slim_cleanup(window, cx))),
            )
            .into_any_element();
        modal_frame(
            Strings::fill(&strings.details_slim_cache_title, &[("app", app_name)]),
            if permanent {
                IconName::OctagonAlert
            } else {
                IconName::TriangleAlert
            },
            if permanent {
                tokens.danger
            } else {
                tokens.warning
            },
            tokens,
            true,
            strings.close.clone(),
            self.scroll_body(body.into_any_element(), tokens),
            footer,
            cx,
        )
    }

    fn render_broken_ref_cleanup_confirm(
        &self,
        candidates: &[BrokenRefCandidate],
        backup: bool,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = candidates.len().to_string();
        let body_text = Strings::fill(
            if backup {
                &strings.cleanup_broken_confirm_backup_body
            } else {
                &strings.cleanup_broken_confirm_permanent_body
            },
            &[("count", &count)],
        );
        let (hint_icon, hint_color, hint_title, hint_body) = if backup {
            (
                IconName::ShieldCheck,
                tokens.accent,
                None,
                strings.cleanup_broken_backup_hint.clone(),
            )
        } else {
            (
                IconName::OctagonAlert,
                tokens.danger,
                Some(strings.cleanup_broken_permanent_warning_title.clone()),
                strings.cleanup_broken_permanent_warning.clone(),
            )
        };
        let body = v_flex()
            .id("broken-ref-cleanup-confirm-body")
            .test_support()
            .w_full()
            .gap(metrics::SPACE_3)
            .child(
                div()
                    .text_size(metrics::FONT_MD)
                    .text_color(tokens.text)
                    .child(body_text),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.border)
                    .bg(tokens.muted)
                    .p(metrics::SPACE_3)
                    .children(candidates.iter().take(5).map(|item| {
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_start()
                                    .gap(metrics::SPACE_2)
                                    .child(div().flex_shrink_0().child(pill(
                                        broken_kind_label(item.kind, strings),
                                        tokens.warning_subtle,
                                        tokens.warning,
                                    )))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(metrics::FONT_SM)
                                            .text_color(tokens.text)
                                            .line_clamp(2)
                                            .child(item.target_path.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(metrics::FONT_XS)
                                    .text_color(tokens.text_muted)
                                    .child(Strings::fill(
                                        &strings.cleanup_broken_source,
                                        &[("source", item.source_location.as_str())],
                                    )),
                            )
                    }))
                    .when(candidates.len() > 5, |this| {
                        this.child(
                            div()
                                .text_size(metrics::FONT_XS)
                                .text_color(tokens.text_muted)
                                .child(Strings::fill(
                                    &strings.cleanup_broken_more,
                                    &[("count", &(candidates.len() - 5).to_string())],
                                )),
                        )
                    }),
            )
            .child(
                v_flex()
                    .id("broken-ref-cleanup-backup-panel")
                    .test_support()
                    .w_full()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(if backup { tokens.border } else { tokens.danger })
                    .bg(tokens.muted)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_3)
                    .child(
                        Checkbox::new("broken-ref-cleanup-backup")
                            .checked(backup)
                            .label(strings.cleanup_broken_backup_option.clone())
                            .on_click(cx.listener(|this, checked, _window, cx| {
                                this.set_broken_ref_backup(*checked, cx);
                            })),
                    )
                    .child(
                        h_flex()
                            .id("broken-ref-cleanup-backup-hint")
                            .test_support()
                            .w_full()
                            .items_start()
                            .gap(metrics::SPACE_2)
                            .child(
                                Icon::new(hint_icon)
                                    .with_size(metrics::ICON_SM)
                                    .text_color(hint_color),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .when_some(hint_title, |this, title| {
                                        this.child(
                                            div()
                                                .text_size(metrics::FONT_SM)
                                                .font_semibold()
                                                .text_color(tokens.danger)
                                                .child(title),
                                        )
                                    })
                                    .child(
                                        div()
                                            .text_size(metrics::FONT_SM)
                                            .text_color(if backup {
                                                tokens.text_muted
                                            } else {
                                                tokens.danger
                                            })
                                            .child(hint_body),
                                    ),
                            ),
                    ),
            );

        let footer = h_flex()
            .gap(metrics::SPACE_2)
            .child(
                action_button(
                    "broken-ref-cleanup-cancel",
                    strings.cleanup_broken_confirm_cancel.clone(),
                    ActionTone::Secondary,
                )
                .on_click(cx.listener(|this, _, window, cx| this.close_modal(window, cx))),
            )
            .child(
                action_button(
                    "broken-ref-cleanup-confirm",
                    if backup {
                        strings.cleanup_broken_confirm_backup_action.clone()
                    } else {
                        strings.cleanup_broken_confirm_permanent_action.clone()
                    },
                    if backup {
                        ActionTone::Warning
                    } else {
                        ActionTone::Danger
                    },
                )
                .on_click(
                    cx.listener(|this, _, window, cx| this.confirm_broken_ref_cleanup(window, cx)),
                ),
            )
            .into_any_element();

        modal_frame(
            strings.cleanup_broken_confirm_title.clone(),
            IconName::TriangleAlert,
            if backup {
                tokens.warning
            } else {
                tokens.danger
            },
            tokens,
            false,
            strings.cleanup_broken_confirm_cancel.clone(),
            self.scroll_body(body.into_any_element(), tokens),
            footer,
            cx,
        )
    }

    fn render_backups_modal(
        &self,
        action_error: Option<&str>,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono_font = cx.theme().mono_font_family.clone();
        let mut body = v_flex().w_full().gap(metrics::SPACE_3);
        if let Some(error) = action_error {
            body = body.child(
                h_flex()
                    .id("backups-error-banner")
                    .test_support()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.danger)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.danger),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::FONT_SM)
                            .text_color(tokens.danger)
                            .child(error.to_string()),
                    ),
            );
        }
        match &self.backups.items {
            None if self.backups.loading => {
                body = body.child(
                    v_flex()
                        .id("backups-loading")
                        .test_support()
                        .w_full()
                        .items_center()
                        .gap(metrics::SPACE_2)
                        .py(metrics::SPACE_6)
                        .child(loading_spinner(metrics::ICON_LG, tokens.text_muted))
                        .child(
                            div()
                                .text_size(metrics::FONT_MD)
                                .text_color(tokens.text_muted)
                                .child(strings.backups_loading.clone()),
                        ),
                );
            }
            None => {
                let error = self
                    .backups
                    .error
                    .clone()
                    .unwrap_or_else(|| strings.backups_error.clone());
                body = body.child(
                    v_flex()
                        .id("backups-error")
                        .test_support()
                        .w_full()
                        .items_center()
                        .gap(metrics::SPACE_2)
                        .py(metrics::SPACE_5)
                        .child(state_icon(
                            IconName::CircleAlert,
                            tokens.danger,
                            metrics::ICON_LG,
                        ))
                        .child(
                            div()
                                .max_w(px(420.))
                                .text_center()
                                .text_size(metrics::FONT_SM)
                                .text_color(tokens.text_muted)
                                .child(Strings::fill(
                                    &strings.backups_error,
                                    &[("detail", &error)],
                                )),
                        )
                        .child(
                            Button::new("backups-retry")
                                .secondary()
                                .small()
                                .label(strings.backups_retry.clone())
                                .on_click(cx.listener(|this, _, _, cx| this.refresh_backups(cx))),
                        ),
                );
            }
            Some(items) if items.is_empty() => {
                body = body.child(
                    v_flex()
                        .id("backups-empty")
                        .test_support()
                        .w_full()
                        .items_center()
                        .gap(metrics::SPACE_2)
                        .py(metrics::SPACE_6)
                        .child(state_icon(
                            IconName::ArchiveRestore,
                            tokens.text_muted,
                            metrics::ICON_XL,
                        ))
                        .child(
                            div()
                                .text_size(metrics::FONT_LG)
                                .font_semibold()
                                .child(strings.backups_empty_title.clone()),
                        )
                        .child(
                            div()
                                .max_w(px(420.))
                                .text_center()
                                .text_size(metrics::FONT_MD)
                                .text_color(tokens.text_muted)
                                .child(strings.backups_empty_body.clone()),
                        ),
                );
            }
            Some(items) => {
                let total_bytes = items.iter().fold(0_u64, |total, backup| {
                    total.saturating_add(backup.total_size_bytes)
                });
                body = body.child(
                    div()
                        .text_size(metrics::FONT_SM)
                        .text_color(tokens.text_muted)
                        .child(Strings::fill(
                            &strings.backups_summary,
                            &[
                                ("count", &items.len().to_string()),
                                ("size", &format_size_bytes(total_bytes)),
                            ],
                        )),
                );
                let mut retention_notes = Vec::new();
                if self.settings.backup_warn_mb > 0 {
                    let limit_bytes = u64::from(self.settings.backup_warn_mb) * 1024 * 1024;
                    if total_bytes >= limit_bytes {
                        retention_notes.push(Strings::fill(
                            &strings.backups_retention_notice_size,
                            &[
                                ("size", &format_size_bytes(total_bytes)),
                                ("limit", &self.settings.backup_warn_mb.to_string()),
                            ],
                        ));
                    }
                }
                if self.settings.backup_retention_days > 0 {
                    let max_age_secs = u64::from(self.settings.backup_retention_days) * 86_400;
                    let cutoff = unis_app::unix_now().saturating_sub(max_age_secs);
                    let old_count = items
                        .iter()
                        .filter(|backup| backup.created_at > 0 && backup.created_at < cutoff)
                        .count();
                    if old_count > 0 {
                        retention_notes.push(Strings::fill(
                            &strings.backups_retention_notice_old,
                            &[
                                ("count", &old_count.to_string()),
                                ("days", &self.settings.backup_retention_days.to_string()),
                            ],
                        ));
                    }
                }
                if !retention_notes.is_empty() {
                    body = body.child(
                        div()
                            .id("backups-retention-notice")
                            .test_support()
                            .w_full()
                            .child(notice_panel(
                                NoticeTone::Warning,
                                strings.backups_retention_notice_title.clone(),
                                retention_notes.join(" "),
                                tokens,
                            )),
                    );
                }
                if let Some(error) = &self.backups.error {
                    body = body.child(
                        h_flex()
                            .id("backups-refresh-error")
                            .test_support()
                            .items_start()
                            .gap(metrics::SPACE_2)
                            .rounded(metrics::RADIUS_MD)
                            .border_1()
                            .border_color(tokens.warning)
                            .px(metrics::SPACE_3)
                            .py(metrics::SPACE_2)
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .with_size(metrics::ICON_SM)
                                    .text_color(tokens.warning),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(metrics::FONT_SM)
                                    .text_color(tokens.warning)
                                    .child(Strings::fill(
                                        &strings.backups_error,
                                        &[("detail", error)],
                                    )),
                            ),
                    );
                }
                for (index, backup) in items.iter().enumerate() {
                    let app_name = backup
                        .app_name
                        .clone()
                        .filter(|value| !value.trim().is_empty())
                        .unwrap_or_else(|| strings.backup_unknown_app.clone());
                    let summary = Strings::fill(
                        &strings.backup_summary_line,
                        &[
                            ("count", &backup.entry_count.to_string()),
                            ("size", &format_size_bytes(backup.total_size_bytes)),
                        ],
                    );
                    let backup_id = Strings::fill(&strings.backup_id_line, &[("id", &backup.id)]);
                    let restore_id = backup.id.clone();
                    let delete_backup = backup.clone();
                    body = body.child(
                        h_flex()
                            .id(format!("backup-row-{index}"))
                            .test_support()
                            .w_full()
                            .items_center()
                            .gap(metrics::SPACE_3)
                            .rounded(metrics::RADIUS_MD)
                            .border_1()
                            .border_color(tokens.border)
                            .px(metrics::SPACE_3)
                            .py(metrics::SPACE_3)
                            .child(
                                Icon::new(IconName::ArchiveRestore)
                                    .with_size(metrics::ICON_MD)
                                    .text_color(tokens.accent),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(metrics::SPACE_1)
                                    .child(
                                        div()
                                            .text_size(metrics::FONT_MD)
                                            .font_semibold()
                                            .truncate()
                                            .child(app_name),
                                    )
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(metrics::SPACE_2)
                                            .child(pill(summary, tokens.muted, tokens.text_muted))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .font_family(mono_font.clone())
                                                    .text_size(metrics::FONT_XS)
                                                    .text_color(tokens.text_muted)
                                                    .truncate()
                                                    .child(backup_id),
                                            ),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .gap(metrics::SPACE_2)
                                    .child(
                                        Button::new(format!("backup-restore-{index}"))
                                            .secondary()
                                            .small()
                                            .icon(IconName::ArchiveRestore)
                                            .label(strings.backup_restore.clone())
                                            .tooltip(strings.backup_restore_tooltip.clone())
                                            .accessibility_label(
                                                strings.backup_restore_tooltip.clone(),
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.begin_restore(
                                                    restore_id.clone(),
                                                    RestoreOrigin::Backups,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new(format!("backup-delete-{index}"))
                                            .ghost()
                                            .small()
                                            .icon(IconName::Trash)
                                            .label(strings.backup_delete.clone())
                                            .tooltip(strings.backup_delete_tooltip.clone())
                                            .accessibility_label(
                                                strings.backup_delete_tooltip.clone(),
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.request_delete_backup(
                                                    delete_backup.clone(),
                                                    cx,
                                                );
                                            })),
                                    ),
                            ),
                    );
                }
            }
        }
        let footer = h_flex()
            .gap(metrics::SPACE_2)
            .child(
                Button::new("backups-refresh")
                    .secondary()
                    .small()
                    .icon(IconName::RefreshCw)
                    .label(strings.backups_refresh.clone())
                    .loading(self.backups.loading)
                    .disabled(self.backups.loading)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_backups(cx))),
            )
            .child(
                Button::new("modal-ok")
                    .primary()
                    .small()
                    .label(strings.close.clone())
                    .on_click(cx.listener(|this, _, window, cx| this.close_modal(window, cx))),
            )
            .into_any_element();
        modal_frame(
            strings.backups_title.clone(),
            IconName::ArchiveRestore,
            tokens.accent,
            tokens,
            true,
            strings.close.clone(),
            self.scroll_body(body.into_any_element(), tokens),
            footer,
            cx,
        )
    }

    fn render_restore_confirm(
        &self,
        plan: &RestorePlan,
        overwrite: bool,
        selected: &[bool],
        origin: RestoreOrigin,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono_font = cx.theme().mono_font_family.clone();
        let selected_count = selected.iter().filter(|selected| **selected).count();
        let conflicts = plan
            .items
            .iter()
            .zip(selected.iter())
            .filter(|(item, selected)| **selected && item.exists)
            .count();
        let app_name = plan
            .manifest
            .app_name
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| strings.backup_unknown_app.clone());
        let mut body = v_flex()
            .w_full()
            .gap(metrics::SPACE_3)
            .child(div().text_size(metrics::FONT_MD).child(Strings::fill(
                &strings.restore_confirm_body,
                &[("count", &selected_count.to_string())],
            )))
            .child(
                v_flex()
                    .w_full()
                    .gap(metrics::SPACE_1)
                    .rounded(metrics::RADIUS_MD)
                    .bg(tokens.muted)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        div()
                            .text_size(metrics::FONT_SM)
                            .font_semibold()
                            .child(app_name),
                    )
                    .child(
                        div()
                            .font_family(mono_font.clone())
                            .text_size(metrics::FONT_XS)
                            .text_color(tokens.text_muted)
                            .truncate()
                            .child(Strings::fill(
                                &strings.backup_id_line,
                                &[("id", &plan.manifest.id)],
                            )),
                    ),
            );
        if conflicts > 0 {
            body = body.child(
                h_flex()
                    .id("restore-conflict-warning")
                    .test_support()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.warning)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::FONT_SM)
                            .child(Strings::fill(
                                &strings.restore_conflict_warning,
                                &[("count", &conflicts.to_string())],
                            )),
                    ),
            );
        } else {
            body = body.child(
                h_flex()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.border)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::CircleCheck)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.success),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::FONT_SM)
                            .text_color(tokens.text_muted)
                            .child(strings.restore_conflict_none.clone()),
                    ),
            );
        }
        let mut items_box = v_flex()
            .id("restore-items")
            .test_support()
            .w_full()
            .gap(metrics::SPACE_1)
            .rounded(metrics::RADIUS_MD)
            .border_1()
            .border_color(tokens.border)
            .px(metrics::SPACE_3)
            .py(metrics::SPACE_2);
        for (index, item) in plan.items.iter().enumerate() {
            let checked = selected.get(index).copied().unwrap_or(false);
            items_box = items_box.child(
                h_flex()
                    .id(format!("restore-item-{index}"))
                    .test_support()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .child(
                        Checkbox::new(format!("restore-item-check-{index}"))
                            .checked(checked)
                            .on_click(cx.listener(move |this, checked, _window, cx| {
                                this.toggle_restore_item(index, *checked, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(mono_font.clone())
                            .text_size(metrics::FONT_XS)
                            .truncate()
                            .child(target_label(&item.target)),
                    )
                    .when(item.exists, |this| {
                        this.child(pill(
                            strings.restore_conflict_badge.clone(),
                            tokens.muted,
                            tokens.warning,
                        ))
                    }),
            );
        }
        body = body.child(items_box);
        if conflicts > 0 {
            body = body.child(
                Checkbox::new("restore-overwrite")
                    .label(strings.restore_overwrite.clone())
                    .checked(overwrite)
                    .on_click(cx.listener(|this, checked, _window, cx| {
                        this.set_restore_overwrite(*checked, cx);
                    })),
            );
        }
        let confirm_label = if conflicts > 0 {
            strings.restore_overwrite_action.clone()
        } else {
            strings.restore_confirm_action.clone()
        };
        let confirm_button = if conflicts > 0 {
            Button::new("restore-confirm").warning().small()
        } else {
            Button::new("restore-confirm").primary().small()
        }
        .label(confirm_label)
        .disabled(selected_count == 0 || (conflicts > 0 && !overwrite))
        .on_click(cx.listener(|this, _, _, cx| this.confirm_restore(cx)));
        let back_button = match origin {
            RestoreOrigin::Backups => Button::new("restore-back")
                .secondary()
                .small()
                .label(strings.back_to_backups.clone())
                .on_click(cx.listener(|this, _, _, cx| this.back_to_backups(cx)))
                .into_any_element(),
            RestoreOrigin::History => Button::new("restore-back")
                .secondary()
                .small()
                .label(strings.close.clone())
                .on_click(cx.listener(|this, _, window, cx| this.close_modal(window, cx)))
                .into_any_element(),
        };
        let footer = h_flex()
            .gap(metrics::SPACE_2)
            .child(back_button)
            .child(confirm_button)
            .into_any_element();
        modal_frame(
            strings.restore_confirm_title.clone(),
            IconName::ArchiveRestore,
            if conflicts > 0 {
                tokens.warning
            } else {
                tokens.accent
            },
            tokens,
            true,
            strings.close.clone(),
            self.scroll_body(body.into_any_element(), tokens),
            footer,
            cx,
        )
    }

    fn render_delete_backup_confirm(
        &self,
        backup: &BackupSummary,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let app_name = backup
            .app_name
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| strings.backup_unknown_app.clone());
        let body = v_flex()
            .w_full()
            .gap(metrics::SPACE_3)
            .child(
                h_flex()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.warning)
                    .bg(tokens.muted)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::FONT_SM)
                            .child(Strings::fill(
                                &strings.delete_backup_confirm_body,
                                &[
                                    ("app", &app_name),
                                    ("id", &backup.id),
                                    ("count", &backup.entry_count.to_string()),
                                    ("size", &format_size_bytes(backup.total_size_bytes)),
                                ],
                            )),
                    ),
            )
            .into_any_element();
        let footer = h_flex()
            .gap(metrics::SPACE_2)
            .child(
                Button::new("delete-backup-back")
                    .secondary()
                    .small()
                    .label(strings.back_to_backups.clone())
                    .on_click(cx.listener(|this, _, _, cx| this.back_to_backups(cx))),
            )
            .child(
                Button::new("delete-backup-confirm")
                    .danger()
                    .small()
                    .label(strings.delete_backup_confirm_action.clone())
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_delete_backup(cx))),
            )
            .into_any_element();
        modal_frame(
            strings.delete_backup_confirm_title.clone(),
            IconName::Trash,
            tokens.danger,
            tokens,
            true,
            strings.close.clone(),
            self.scroll_body(body, tokens),
            footer,
            cx,
        )
    }

    fn layout_viewport(&self, window: &Window) -> Size<Pixels> {
        #[cfg(test)]
        if let Some(viewport) = self.capture_viewport {
            return viewport;
        }
        window.viewport_size()
    }

    fn workspace_footer_height(&self) -> Pixels {
        let review =
            if self.detached_review.is_some() && self.modal.is_none() && !self.tasks.has_bar() {
                metrics::REVIEW_STRIP_HEIGHT
            } else {
                px(0.)
            };
        let task = if self.tasks.outcome().is_some() || self.tasks.dock_visible() {
            metrics::TASK_DOCK_HEIGHT
        } else if self.tasks.strip_visible() {
            metrics::TASK_STRIP_HEIGHT
        } else {
            px(0.)
        };
        review + task
    }

    fn hide_task_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.hide() {
            self.focus_active_search(window, cx);
            cx.notify();
        }
    }

    fn show_task_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.show() {
            self.task_focus.focus(window, cx);
            cx.notify();
        }
    }

    fn toggle_task_details(&mut self, cx: &mut Context<Self>) {
        if self.tasks.toggle_details() {
            if self.tasks.details_open() {
                self.task_details_generation = self.task_details_generation.wrapping_add(1);
            }
            cx.notify();
        }
    }

    fn dismiss_task_outcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.dismiss_outcome() {
            self.focus_active_search(window, cx);
            cx.notify();
        }
    }

    fn cancel_active_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tasks.active().map(|task| task.stage().cancel_effect()) {
            Some(CancelEffect::Scan) => self.cancel_active_scan(cx),
            Some(CancelEffect::UninstallWait) => self.cancel_uninstall(cx),
            Some(CancelEffect::CleanupBackup | CancelEffect::CleanupPermanent) => {
                self.cancel_active_cleanup(cx);
            }
            Some(CancelEffect::NotCancellable) | None => {}
        }
        self.task_focus.focus(window, cx);
    }

    fn discard_review(&mut self, cx: &mut Context<Self>) {
        if self.tasks.active().is_some() {
            return;
        }
        if self.detached_review.take().is_some() {
            cx.notify();
        }
    }

    fn resume_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.active().is_some() {
            return;
        }
        let Some(review) = self.detached_review.take() else {
            if self.cleanup_leftover_review.is_some() {
                if self.page != InventoryPage::Cleanup {
                    self.select_page(InventoryPage::Cleanup, window, cx);
                }
                self.apply_cleanup_section(CleanupSection::Leftovers, cx);
                self.tasks.dismiss_outcome();
                self.focus_active_search(window, cx);
                cx.notify();
            }
            return;
        };
        let age = cx
            .background_executor()
            .now()
            .saturating_duration_since(review.detached_at);
        let freshness = if age >= STALE_DETACHED_REVIEW_AGE {
            ReviewFreshness::CachedOrStale
        } else {
            review.freshness
        };
        if self.page == InventoryPage::Cleanup
            && self.restore_inline_cleanup_review(
                review.view.clone(),
                review.app_name.clone(),
                review.reboot_required,
                review.rescan.clone(),
                freshness,
                review.cleanup.clone(),
            )
        {
            self.modal = None;
            cx.notify();
            return;
        }
        self.modal = Some(Modal::Leftovers {
            view: review.view,
            app_name: review.app_name,
            reboot_required: review.reboot_required,
            rescan: review.rescan,
            freshness,
            cleanup: review.cleanup,
        });
        self.modal_focus.focus(window, cx);
        cx.notify();
    }

    fn continue_cleanup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.active().is_some() {
            return;
        }
        let Some(review) = self.detached_review.take() else {
            return;
        };
        if review.view.read(cx).session().summary().selected_count == 0 {
            self.modal = Some(Modal::Leftovers {
                view: review.view,
                app_name: review.app_name,
                reboot_required: review.reboot_required,
                rescan: review.rescan,
                freshness: review.freshness,
                cleanup: review.cleanup,
            });
        } else {
            let mode = self.default_cleanup_mode();
            self.modal = Some(Modal::CleanupConfirm {
                view: review.view,
                app_name: review.app_name,
                reboot_required: review.reboot_required,
                rescan: review.rescan,
                freshness: review.freshness,
                mode,
            });
        }
        self.modal_focus.focus(window, cx);
        cx.notify();
    }

    fn retry_scan(&mut self, retry: ScanRetry, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.active().is_some() {
            return;
        }
        self.tasks.dismiss_outcome();
        match retry {
            ScanRetry::Global => {
                let title = self.locale.strings().scan_global_running_title.clone();
                let actions = self.actions.clone();
                self.spawn_scan_flow(
                    title,
                    false,
                    cx,
                    move |cancel, progress| actions.scan_global_leftovers(cancel, progress),
                    move |view, result, cx| view.finish_global_leftover_scan(result, cx),
                );
            }
            ScanRetry::Target(target) => {
                let title = self.locale.strings().scan_running_title.clone();
                let actions = self.actions.clone();
                let scan_target = target.clone();
                self.spawn_scan_flow(
                    title,
                    false,
                    cx,
                    move |cancel, progress| {
                        actions.scan_uninstalled_leftovers(&scan_target, cancel, progress)
                    },
                    move |view, result, cx| {
                        view.finish_manual_leftover_scan(target, result, cx);
                    },
                );
            }
            ScanRetry::BrokenRefs => self.start_broken_ref_scan(cx),
            ScanRetry::Runtimes => self.start_runtime_analysis(cx),
            ScanRetry::Observation { observation, label } => {
                let title = self
                    .locale
                    .strings()
                    .owner_scan_associations_running
                    .clone();
                let actions = self.actions.clone();
                let scan_obs = (*observation).clone();
                self.spawn_scan_flow(
                    title,
                    false,
                    cx,
                    move |cancel, progress| {
                        actions.scan_associated_leftovers(&scan_obs, cancel, progress)
                    },
                    move |view, result, cx| {
                        view.finish_observation_scan(*observation, label, result, cx);
                    },
                );
            }
        }
        self.task_focus.focus(window, cx);
    }

    fn render_review_strip(&self, strings: &'static Strings, cx: &mut Context<Self>) -> AnyElement {
        let tokens = theme::tokens(cx);
        let Some(review) = &self.detached_review else {
            return div().into_any_element();
        };
        let title = Strings::fill(&strings.review_resume_title, &[("app", &review.app_name)]);
        let strip = h_flex()
            .id("review-strip")
            .test_support()
            .h(metrics::REVIEW_STRIP_HEIGHT)
            .flex_shrink_0()
            .w_full()
            .items_center()
            .gap(metrics::SPACE_2)
            .px(metrics::SPACE_4)
            .border_t_1()
            .border_color(tokens.border)
            .bg(tokens.surface)
            .child(
                Icon::new(IconName::ScanSearch)
                    .with_size(metrics::ICON_SM)
                    .text_color(tokens.accent),
            )
            .child(
                div()
                    .id("review-strip-title")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(metrics::FONT_SM)
                    .child(title),
            )
            .child(
                action_button(
                    "review-resume",
                    strings.review_resume_action.clone(),
                    ActionTone::Primary,
                )
                .on_click(cx.listener(|this, _, window, cx| this.resume_review(window, cx))),
            )
            .child(
                action_button(
                    "review-discard",
                    strings.review_discard.clone(),
                    ActionTone::Quiet,
                )
                .disabled(self.tasks.active().is_some())
                .on_click(cx.listener(|this, _, _, cx| this.discard_review(cx))),
            );
        theme::with_entrance(
            strip,
            format!("review-strip-enter-{}", review.app_name),
            cx,
            theme::MOTION_NORMAL,
            px(6.),
        )
    }

    fn render_task_bar(
        &self,
        strings: &'static Strings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = theme::tokens(cx);
        let target_height = if self.tasks.outcome().is_some() || self.tasks.dock_visible() {
            metrics::TASK_DOCK_HEIGHT
        } else {
            metrics::TASK_STRIP_HEIGHT
        };
        let duration = cx.theme().motion.duration_normal;
        let height = gpui_kit::base::transition(
            "task-bar-height",
            target_height,
            gpui_kit::base::Transition::new(duration),
            window,
            cx,
        );
        let content = if let Some(outcome) = self.tasks.outcome() {
            self.render_task_outcome(outcome, strings, cx)
        } else if self.tasks.dock_visible() {
            self.render_task_dock(strings, cx)
        } else {
            self.render_task_strip(strings, cx)
        };
        v_flex()
            .id("task-bar")
            .test_support()
            .w_full()
            .h(height)
            .flex_shrink_0()
            .justify_end()
            .overflow_hidden()
            .border_t_1()
            .border_color(tokens.border)
            .bg(tokens.surface)
            .child(content)
            .into_any_element()
    }

    fn render_task_dock(&self, strings: &'static Strings, cx: &mut Context<Self>) -> AnyElement {
        let tokens = theme::tokens(cx);
        let Some(task) = self.tasks.active() else {
            return div().into_any_element();
        };
        let cancelling = task.is_cancelling();
        let cancel_label = task_cancel_label(task.stage(), cancelling, strings);
        let cancel_id = task_cancel_button_id(task.stage());
        let effect = cancel_effect_copy(task.cancel_effect(), strings);
        let details_open = self.tasks.details_open();
        let details = self.render_task_details(task.stage(), strings, &tokens);
        let details = details_open.then(|| {
            theme::with_entrance(
                div().w_full().child(details),
                format!("task-details-enter-{}", self.task_details_generation),
                cx,
                theme::MOTION_FAST,
                px(0.),
            )
        });
        let stage_body = self.render_task_stage(task.stage(), cancelling, strings, &tokens);
        let accent = if task.cancel_effect() == CancelEffect::CleanupPermanent {
            tokens.danger
        } else {
            tokens.accent
        };
        let dock = v_flex()
            .id("task-dock")
            .track_focus(&self.task_focus)
            .test_support()
            .h(metrics::TASK_DOCK_HEIGHT)
            .flex_shrink_0()
            .w_full()
            .overflow_hidden()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .px(metrics::SPACE_4)
                    .pt(metrics::SPACE_3)
                    .child(loading_spinner(metrics::ICON_MD, accent))
                    .child(
                        div()
                            .id("task-title")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(metrics::FONT_MD)
                            .font_semibold()
                            .child(task.title().to_string()),
                    )
                    .child(disclosure_toggle(
                        "task-details-toggle",
                        if details_open {
                            strings.task_details_hide.clone()
                        } else {
                            strings.task_details_show.clone()
                        },
                        details_open,
                        cx.listener(|this, _, _, cx| this.toggle_task_details(cx)),
                    ))
                    .child(
                        Button::new("task-hide")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ChevronDown)
                            .label(strings.task_hide.clone())
                            .tooltip(strings.task_hide_tooltip.clone())
                            .accessibility_label(strings.task_hide.clone())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.hide_task_view(window, cx)),
                            ),
                    )
                    .when(
                        task.cancel_effect() != CancelEffect::NotCancellable,
                        |this| {
                            this.child(
                                Button::new(cancel_id)
                                    .secondary()
                                    .small()
                                    .label(cancel_label)
                                    .disabled(cancelling)
                                    .tooltip(effect.clone())
                                    .accessibility_label(task_cancel_label(
                                        task.stage(),
                                        cancelling,
                                        strings,
                                    ))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_active_task(window, cx)
                                    })),
                            )
                        },
                    ),
            )
            .child(
                v_flex()
                    .id("task-dock-body")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scrollbar()
                    .px(metrics::SPACE_4)
                    .pt(metrics::SPACE_2)
                    .pb(metrics::SPACE_3)
                    .gap(metrics::SPACE_2)
                    .child(stage_body)
                    .child(
                        div()
                            .id("task-cancel-effect")
                            .test_support()
                            .text_size(metrics::FONT_XS)
                            .text_color(tokens.text_muted)
                            .child(effect),
                    )
                    .when_some(details, |this, details| this.child(details)),
            );
        theme::with_entrance(
            dock,
            ("task-dock-enter", task.id()),
            cx,
            theme::MOTION_NORMAL,
            px(8.),
        )
    }

    fn render_task_strip(&self, strings: &'static Strings, cx: &mut Context<Self>) -> AnyElement {
        let tokens = theme::tokens(cx);
        let Some(task) = self.tasks.active() else {
            return div().into_any_element();
        };
        let summary = task_strip_summary(task.stage(), task.is_cancelling(), strings);
        let strip = h_flex()
            .id("task-strip")
            .test_support()
            .h(metrics::TASK_STRIP_HEIGHT)
            .flex_shrink_0()
            .w_full()
            .items_center()
            .gap(metrics::SPACE_2)
            .px(metrics::SPACE_4)
            .child(loading_spinner(metrics::ICON_SM, tokens.accent))
            .child(
                div()
                    .id("task-strip-title")
                    .test_support()
                    .flex_shrink_0()
                    .max_w(relative(0.5))
                    .truncate()
                    .text_size(metrics::FONT_SM)
                    .font_semibold()
                    .child(task.title().to_string()),
            )
            .child(
                div()
                    .id("task-strip-summary")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
                    .child(summary),
            )
            .child(
                action_button(
                    "task-strip-view",
                    strings.task_view.clone(),
                    ActionTone::Primary,
                )
                .icon(IconName::ChevronUp)
                .on_click(cx.listener(|this, _, window, cx| this.show_task_view(window, cx))),
            );
        theme::with_entrance(
            strip,
            ("task-strip-enter", task.id()),
            cx,
            theme::MOTION_NORMAL,
            px(6.),
        )
    }

    fn render_task_stage(
        &self,
        stage: &TaskStage,
        cancelling: bool,
        strings: &'static Strings,
        tokens: &theme::Tokens,
    ) -> AnyElement {
        match stage {
            TaskStage::Scan(progress) => {
                render_scan_progress_body(progress, cancelling, strings, tokens)
            }
            TaskStage::BrokenRefScan(progress) => {
                render_broken_ref_scan_progress_body(progress, cancelling, strings, tokens)
            }
            TaskStage::RuntimeAnalysis(progress) => {
                render_runtime_analysis_progress_body(progress, cancelling, strings, tokens)
            }
            TaskStage::Uninstall { stage, .. } => {
                render_uninstall_progress_body(*stage, cancelling, strings, tokens)
            }
            TaskStage::Cleanup { progress, mode } => {
                render_cleanup_progress_body(*progress, *mode, cancelling, strings, tokens)
            }
            TaskStage::BackupRestore { .. } => div()
                .text_size(metrics::FONT_SM)
                .text_color(tokens.text_muted)
                .child(strings.restore_running_body.clone())
                .into_any_element(),
            TaskStage::BackupDelete { .. } => div()
                .text_size(metrics::FONT_SM)
                .text_color(tokens.text_muted)
                .child(strings.delete_running_body.clone())
                .into_any_element(),
            TaskStage::AppxRemove { full_name, .. } => div()
                .text_size(metrics::FONT_SM)
                .text_color(tokens.text_muted)
                .child(full_name.clone())
                .into_any_element(),
            TaskStage::BatchUninstall {
                current_index,
                total,
                current_app,
            } => div()
                .text_size(metrics::FONT_SM)
                .text_color(tokens.text_muted)
                .child(format!("{}/{} · {}", current_index + 1, total, current_app))
                .into_any_element(),
        }
    }

    fn render_task_details(
        &self,
        stage: &TaskStage,
        strings: &'static Strings,
        tokens: &theme::Tokens,
    ) -> AnyElement {
        let mut details = v_flex()
            .id("task-details")
            .test_support()
            .w_full()
            .gap(metrics::SPACE_1);
        match stage {
            TaskStage::Scan(progress) => {
                if progress.phase_count > 0 {
                    let current = (progress.phase_index + 1).min(progress.phase_count);
                    details = details.child(fact_line(
                        "task-detail-phase",
                        Strings::fill(
                            &strings.task_detail_phase,
                            &[
                                ("index", &current.to_string()),
                                ("total", &progress.phase_count.to_string()),
                            ],
                        ),
                        tokens,
                    ));
                }
                if let Some(location) = progress
                    .current_location
                    .as_deref()
                    .map(str::trim)
                    .filter(|location| !location.is_empty())
                {
                    details = details.child(
                        div()
                            .id("scan-progress-location")
                            .test_support()
                            .min_w_0()
                            .w_full()
                            .truncate()
                            .text_size(metrics::FONT_XS)
                            .text_color(tokens.text_muted)
                            .child(Strings::fill(
                                &strings.scan_progress_location,
                                &[("location", location)],
                            )),
                    );
                }
            }
            TaskStage::BrokenRefScan(progress) => {
                if progress.phase_count > 0 {
                    let current = (progress.phase_index + 1).min(progress.phase_count);
                    details = details.child(fact_line(
                        "task-detail-phase",
                        Strings::fill(
                            &strings.task_detail_phase,
                            &[
                                ("index", &current.to_string()),
                                ("total", &progress.phase_count.to_string()),
                            ],
                        ),
                        tokens,
                    ));
                }
            }
            TaskStage::RuntimeAnalysis(progress) => {
                if let Some(app) = progress
                    .current_app
                    .as_deref()
                    .map(str::trim)
                    .filter(|app| !app.is_empty())
                {
                    details = details.child(
                        div()
                            .id("runtime-progress-current")
                            .test_support()
                            .min_w_0()
                            .w_full()
                            .truncate()
                            .text_size(metrics::FONT_XS)
                            .text_color(tokens.text_muted)
                            .child(Strings::fill(
                                &strings.cleanup_runtimes_progress_current,
                                &[("app", app)],
                            )),
                    );
                }
            }
            TaskStage::Uninstall { pid, .. } => {
                if let Some(pid) = pid {
                    details = details.child(fact_line(
                        "uninstall-progress-pid",
                        Strings::fill(
                            &strings.uninstall_progress_pid,
                            &[("pid", &pid.to_string())],
                        ),
                        tokens,
                    ));
                }
            }
            TaskStage::Cleanup { mode, .. } => {
                details = details.child(fact_line(
                    "task-detail-mode",
                    Strings::fill(
                        &strings.task_detail_mode,
                        &[("mode", &cleanup_mode_label(*mode, strings))],
                    ),
                    tokens,
                ));
            }
            TaskStage::BackupRestore { backup_id, .. } | TaskStage::BackupDelete { backup_id } => {
                details = details.child(fact_line(
                    "task-detail-backup-id",
                    Strings::fill(&strings.backup_id_line, &[("id", backup_id)]),
                    tokens,
                ));
            }
            TaskStage::AppxRemove { full_name, .. } => {
                details = details.child(fact_line(
                    "task-detail-appx-full-name",
                    full_name.clone(),
                    tokens,
                ));
            }
            TaskStage::BatchUninstall {
                current_index,
                total,
                current_app,
            } => {
                details = details.child(fact_line(
                    "task-detail-batch",
                    format!("{}/{} · {}", current_index + 1, total, current_app),
                    tokens,
                ));
            }
        }
        details.into_any_element()
    }

    fn render_task_outcome(
        &self,
        outcome: &TaskOutcome,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = theme::tokens(cx);
        let (icon, color) = notice_presentation(outcome.tone, &tokens);
        let has_primary = outcome.action.is_some();
        let mut actions = h_flex().flex_wrap().items_center().gap(metrics::SPACE_2);
        if let Some(action) = &outcome.action {
            actions = match action {
                TaskOutcomeAction::RetryScan(retry) => {
                    let retry = retry.clone();
                    actions.child(
                        action_button(
                            "task-outcome-retry",
                            strings.retry.clone(),
                            ActionTone::Primary,
                        )
                        .icon(IconName::RefreshCw)
                        .on_click(cx.listener(
                            move |this, _, window, cx| this.retry_scan(retry.clone(), window, cx),
                        )),
                    )
                }
                TaskOutcomeAction::ReviewLeftovers => actions.child(
                    action_button(
                        "task-outcome-review",
                        strings.task_outcome_review.clone(),
                        ActionTone::Primary,
                    )
                    .icon(IconName::ScanSearch)
                    .on_click(cx.listener(|this, _, window, cx| this.resume_review(window, cx))),
                ),
                TaskOutcomeAction::ContinueCleanup => actions.child(
                    action_button(
                        "task-outcome-continue",
                        strings.task_outcome_continue_cleanup.clone(),
                        ActionTone::Primary,
                    )
                    .icon(IconName::TriangleAlert)
                    .on_click(cx.listener(|this, _, window, cx| this.continue_cleanup(window, cx))),
                ),
                TaskOutcomeAction::ViewBackups => actions.child(
                    action_button(
                        "task-outcome-backups",
                        strings.view_backups.clone(),
                        ActionTone::Primary,
                    )
                    .icon(IconName::ArchiveRestore)
                    .on_click(cx.listener(|this, _, window, cx| this.open_backups(window, cx))),
                ),
            };
        }
        actions = actions.child(
            action_button(
                "task-outcome-dismiss",
                strings.task_outcome_dismiss.clone(),
                if has_primary {
                    ActionTone::Secondary
                } else {
                    ActionTone::Primary
                },
            )
            .on_click(cx.listener(|this, _, window, cx| this.dismiss_task_outcome(window, cx))),
        );
        let outcome_view = v_flex()
            .id("task-outcome")
            .track_focus(&self.task_focus)
            .test_support()
            .h(metrics::TASK_DOCK_HEIGHT)
            .flex_shrink_0()
            .w_full()
            .overflow_hidden()
            .child(
                v_flex()
                    .id("task-outcome-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scrollbar()
                    .child(
                        h_flex()
                            .w_full()
                            .items_start()
                            .gap(metrics::SPACE_3)
                            .px(metrics::SPACE_4)
                            .py(metrics::SPACE_3)
                            .child(
                                Icon::new(icon)
                                    .with_size(metrics::ICON_MD)
                                    .flex_shrink_0()
                                    .text_color(color),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(metrics::SPACE_1)
                                    .child(
                                        div()
                                            .id("task-outcome-title")
                                            .test_support()
                                            .text_size(metrics::FONT_LG)
                                            .font_semibold()
                                            .child(outcome.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .id("task-outcome-body")
                                            .test_support()
                                            .text_size(metrics::FONT_SM)
                                            .text_color(tokens.text_muted)
                                            .child(outcome.body.clone()),
                                    )
                                    .child(actions)
                                    .when_some(outcome.receipt.as_ref(), |this, receipt| {
                                        this.child(render_receipt(
                                            "task-outcome-receipt",
                                            receipt,
                                            strings,
                                            &tokens,
                                        ))
                                    }),
                            ),
                    ),
            );
        theme::with_entrance(
            outcome_view,
            format!("task-outcome-enter-{}-{}", outcome.title, outcome.body),
            cx,
            theme::MOTION_NORMAL,
            px(6.),
        )
    }

    fn render_status_bar(
        &self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tokens = theme::tokens(cx);
        let shown = self.table.read(cx).delegate().rows_count(cx);
        let total = self.snapshot.as_ref().map_or(0, |apps| {
            apps.iter()
                .filter(|app| self.filter.category.contains(app))
                .count()
        });
        let left = if self.page == InventoryPage::Settings {
            strings.settings.clone()
        } else if self.page == InventoryPage::Cleanup {
            strings.page_cleanup.clone()
        } else if self.page == InventoryPage::History {
            strings.page_history.clone()
        } else if self.loading && self.snapshot.is_none() {
            strings.status_loading.clone()
        } else {
            Strings::fill(
                &strings.status_counts,
                &[("shown", &shown.to_string()), ("total", &total.to_string())],
            )
        };
        let right = if self.error.is_some() && self.snapshot.is_some() {
            strings.status_error.clone()
        } else {
            String::new()
        };
        let backup_status = if self.backups.loading && self.backups.items.is_none() {
            strings.status_backups_loading.clone()
        } else {
            match &self.backups.items {
                Some(items) if items.is_empty() => strings.status_backups_empty.clone(),
                Some(items) => {
                    let total_bytes = items.iter().fold(0_u64, |total, backup| {
                        total.saturating_add(backup.total_size_bytes)
                    });
                    Strings::fill(
                        &strings.status_backups_summary,
                        &[
                            ("count", &items.len().to_string()),
                            ("size", &format_size_bytes(total_bytes)),
                        ],
                    )
                }
                None => strings.status_backups_error.clone(),
            }
        };
        StatusBar::new()
            .h(metrics::STATUS_BAR_HEIGHT)
            .flex_shrink_0()
            .px(metrics::SPACE_4)
            .border_t_1()
            .border_color(tokens.border)
            .bg(tokens.chrome)
            .left(
                div()
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
                    .child(left),
            )
            .right(
                h_flex()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
                    .child(backup_status)
                    .when(!right.is_empty(), |this| this.child(right)),
            )
    }
}

impl Render for InventoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render(window, cx)
    }
}

fn supports_silent_uninstall(app: &InstalledApp) -> bool {
    matches!(app.source, AppSource::Msi { .. })
        || app
            .quiet_uninstall_string
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
}

fn is_appx(app: &InstalledApp) -> bool {
    matches!(app.source, AppSource::Appx { .. })
}

fn pixel_to_width(pixels: Pixels) -> u16 {
    let value = f32::from(pixels);
    if !value.is_finite() {
        0
    } else {
        value.round().clamp(0., f32::from(u16::MAX)) as u16
    }
}

fn column_widths_from_pixels(widths: &[Pixels]) -> Option<ColumnWidths> {
    if widths.len() < COLUMNS.len() {
        return None;
    }
    let mut values = [0_u16; 5];
    for (slot, width) in values.iter_mut().zip(widths) {
        *slot = pixel_to_width(*width);
    }
    Some(ColumnWidths::from_array(values).clamped())
}

fn fit_column_widths(preferred: ColumnWidths, available: f32) -> ColumnWidths {
    let preferred = preferred.clamped();
    if !available.is_finite() || available <= 0. {
        return preferred;
    }
    let widths = preferred.to_array();
    let minimums = COLUMN_LIMITS.map(|(minimum, _)| minimum);
    let preferred_sum: i32 = widths.iter().map(|value| i32::from(*value)).sum();
    let available = available.floor() as i32;
    let minimum_sum: i32 = minimums.iter().map(|value| i32::from(*value)).sum();
    if preferred_sum <= available {
        return preferred;
    }
    if available <= minimum_sum {
        return ColumnWidths::from_array(minimums);
    }
    let spare = available - minimum_sum;
    let extras = std::array::from_fn::<i32, 5, _>(|index| {
        i32::from(widths[index]) - i32::from(minimums[index])
    });
    let preferred_extra: i32 = extras.iter().sum();
    if preferred_extra <= 0 {
        return ColumnWidths::from_array(minimums);
    }
    let mut result = minimums;
    let mut used = 0_i32;
    let mut remainders = Vec::with_capacity(widths.len());
    for (index, &extra) in extras.iter().enumerate() {
        let share = spare * extra / preferred_extra;
        result[index] = minimums[index].saturating_add(share as u16);
        used += share;
        remainders.push((spare * extra % preferred_extra, index));
    }
    remainders.sort_by(|left, right| right.0.cmp(&left.0).then(left.1.cmp(&right.1)));
    for (_, index) in remainders {
        if used >= spare {
            break;
        }
        if result[index] < widths[index] {
            result[index] += 1;
            used += 1;
        }
    }
    ColumnWidths::from_array(result)
}

fn split_column_resize(
    before: ColumnWidths,
    index: usize,
    delta: i32,
    available: Option<Pixels>,
) -> ColumnWidths {
    let mut after = before.to_array().map(i32::from);
    let available = available.map(|width| f32::from(width).floor() as i32);
    let limits = COLUMN_LIMITS.map(|(minimum, maximum)| (i32::from(minimum), i32::from(maximum)));

    if index + 1 >= after.len() {
        let (minimum, maximum) = limits[index];
        let mut width = (after[index] + delta).clamp(minimum, maximum);
        if let Some(limit) = available {
            let others: i32 = after
                .iter()
                .enumerate()
                .filter(|(position, _)| *position != index)
                .map(|(_, value)| *value)
                .sum();
            width = width.min((limit - others).max(minimum));
        }
        after[index] = width;
        return ColumnWidths::from_array(after.map(|value| value as u16)).clamped();
    }

    let (left, right) = (index, index + 1);
    if delta > 0 {
        let movement = delta
            .min(limits[left].1 - after[left])
            .min(after[right] - limits[right].0);
        after[left] += movement;
        after[right] -= movement;
    } else if delta < 0 {
        let amount = -delta;
        let movement = amount
            .min(after[left] - limits[left].0)
            .min(limits[right].1 - after[right]);
        after[left] -= movement;
        after[right] += movement;
    }
    ColumnWidths::from_array(after.map(|value| value as u16)).clamped()
}

fn preferences_for_fitted_display(
    after: ColumnWidths,
    old_preferred: ColumnWidths,
    available: Option<Pixels>,
) -> ColumnWidths {
    let Some(available) = available else {
        return after.clamped();
    };
    let limit = f32::from(available).floor() as i32;
    let after_values = after.to_array().map(i32::from);
    let after_sum: i32 = after_values.iter().sum();
    if after_sum != limit {
        return after.clamped();
    }
    let minimums = COLUMN_LIMITS.map(|(minimum, _)| i32::from(minimum));
    let maximums = COLUMN_LIMITS.map(|(_, maximum)| i32::from(maximum));
    let minimum_sum: i32 = minimums.iter().sum();
    let spare = limit - minimum_sum;
    if spare <= 0 {
        return after.clamped();
    }
    let old_values = old_preferred.to_array().map(i32::from);
    let old_total: i32 = old_values
        .iter()
        .zip(minimums)
        .map(|(value, minimum)| (value - minimum).max(0))
        .sum();
    if old_total <= 0 {
        return after.clamped();
    }
    let target: [i32; 5] = std::array::from_fn(|index| {
        let extra =
            (after_values[index] - minimums[index]).clamp(0, maximums[index] - minimums[index]);
        let scaled =
            (i64::from(extra) * i64::from(old_total) + i64::from(spare) / 2) / i64::from(spare);
        scaled.clamp(0, i64::from(maximums[index] - minimums[index])) as i32
    });
    search_fitted_preferences(&target, &minimums, &maximums, after, available)
        .map(|extras| {
            ColumnWidths::from_array(std::array::from_fn(|index| {
                (minimums[index] + extras[index]) as u16
            }))
        })
        .unwrap_or_else(|| after.clamped())
        .clamped()
}

fn search_fitted_preferences(
    target: &[i32; 5],
    minimums: &[i32; 5],
    maximums: &[i32; 5],
    expected: ColumnWidths,
    available: Pixels,
) -> Option<[i32; 5]> {
    struct Search {
        target: [i32; 5],
        minimums: [i32; 5],
        maximums: [i32; 5],
        expected: ColumnWidths,
        available: Pixels,
        target_total: i32,
        best: Option<((i32, i32), [i32; 5])>,
    }

    impl Search {
        fn visit(&mut self, index: usize, extras: &mut [i32; 5]) {
            if index == extras.len() {
                let values = std::array::from_fn(|position| {
                    (self.minimums[position] + extras[position]) as u16
                });
                let candidate = ColumnWidths::from_array(values);
                if fit_column_widths(candidate, f32::from(self.available)) != self.expected {
                    return;
                }
                let distance: i32 = extras
                    .iter()
                    .zip(self.target)
                    .map(|(value, target)| (value - target).abs())
                    .sum();
                let total: i32 = extras.iter().sum();
                let score = (distance, (total - self.target_total).abs());
                if self.best.as_ref().is_none_or(|(best, _)| score < *best) {
                    self.best = Some((score, *extras));
                }
                return;
            }
            let capacity = self.maximums[index] - self.minimums[index];
            let lower = (self.target[index] - 2).max(0);
            let upper = (self.target[index] + 2).min(capacity);
            for value in lower..=upper {
                extras[index] = value;
                self.visit(index + 1, extras);
            }
        }
    }

    let mut search = Search {
        target: *target,
        minimums: *minimums,
        maximums: *maximums,
        expected,
        available,
        target_total: target.iter().sum(),
        best: None,
    };
    let mut extras = [0_i32; 5];
    search.visit(0, &mut extras);
    search.best.map(|(_, extras)| extras)
}

fn render_busy_modal(title: &str, message: &str, tokens: &theme::Tokens) -> AnyElement {
    v_flex()
        .w_full()
        .min_h_0()
        .child(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap(metrics::SPACE_2)
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_4)
                .border_b_1()
                .border_color(tokens.border)
                .child(loading_spinner(metrics::ICON_MD, tokens.accent))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(metrics::FONT_XL)
                        .font_semibold()
                        .truncate()
                        .child(title.to_string()),
                ),
        )
        .child(
            div()
                .w_full()
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_5)
                .text_size(metrics::FONT_MD)
                .text_color(tokens.text_muted)
                .child(message.to_string()),
        )
        .into_any_element()
}

fn render_uninstall_progress_body(
    stage: UninstallProgress,
    cancelling: bool,
    strings: &'static Strings,
    tokens: &theme::Tokens,
) -> AnyElement {
    let stage_label = if cancelling {
        strings.uninstall_cancelling.clone()
    } else {
        match stage {
            UninstallProgress::CapturingBaseline => {
                strings.uninstall_stage_capturing_snapshot.clone()
            }
            UninstallProgress::ProcessStarted { .. } => {
                strings.uninstall_stage_waiting_exit.clone()
            }
            UninstallProgress::State(state) => match state {
                JobState::Queued | JobState::Preparing => strings.uninstall_stage_preparing.clone(),
                JobState::Elevating => strings.uninstall_stage_elevating.clone(),
                JobState::Running => strings.uninstall_stage_running.clone(),
                JobState::WaitingExit
                | JobState::Succeeded
                | JobState::Failed
                | JobState::Cancelled => strings.uninstall_stage_waiting_exit.clone(),
            },
        }
    };
    v_flex()
        .id("uninstall-progress")
        .test_support()
        .w_full()
        .gap(metrics::SPACE_2)
        .child(
            div()
                .id("uninstall-progress-stage")
                .test_support()
                .text_size(metrics::FONT_MD)
                .font_semibold()
                .text_color(tokens.text)
                .child(stage_label),
        )
        .child(
            div()
                .text_size(metrics::FONT_SM)
                .text_color(tokens.text_muted)
                .child(strings.uninstall_running_body.clone()),
        )
        .into_any_element()
}

fn render_cleanup_progress_body(
    progress: CleanupProgress,
    mode: CleanupMode,
    cancelling: bool,
    strings: &'static Strings,
    tokens: &theme::Tokens,
) -> AnyElement {
    let permanent = mode == CleanupMode::Permanent;
    let stage_label = if cancelling {
        if permanent {
            strings.leftover_cleaning_cancelling_permanent.clone()
        } else {
            strings.leftover_cleaning_cancelling.clone()
        }
    } else {
        match progress.phase {
            CleanupPhase::CheckingOccupancy => strings.leftover_cleaning_stage_occupancy.clone(),
            CleanupPhase::Capturing => strings.leftover_cleaning_stage_capturing.clone(),
            CleanupPhase::Finalizing => strings.leftover_cleaning_stage_finalizing.clone(),
            CleanupPhase::Deleting => strings.leftover_cleaning_stage_deleting.clone(),
        }
    };
    let show_count =
        progress.phase != CleanupPhase::CheckingOccupancy && progress.total_targets > 0;
    let count_line = show_count.then(|| {
        Strings::fill(
            if progress.phase == CleanupPhase::Deleting {
                &strings.leftover_cleaning_progress_deleted
            } else {
                &strings.leftover_cleaning_progress_count
            },
            &[
                ("completed", &progress.completed_targets.to_string()),
                ("total", &progress.total_targets.to_string()),
            ],
        )
    });
    v_flex()
        .id("cleanup-progress")
        .test_support()
        .w_full()
        .gap(metrics::SPACE_2)
        .child(
            div()
                .id("cleanup-progress-stage")
                .test_support()
                .text_size(metrics::FONT_MD)
                .font_semibold()
                .text_color(tokens.text)
                .child(stage_label),
        )
        .child(
            div()
                .text_size(metrics::FONT_SM)
                .text_color(tokens.text_muted)
                .child(if permanent {
                    strings.leftover_cleaning_permanent_body.clone()
                } else {
                    strings.leftover_cleaning_body.clone()
                }),
        )
        .when_some(count_line, |this, line| {
            this.child(
                div()
                    .id("cleanup-progress-count")
                    .test_support()
                    .text_size(metrics::FONT_SM)
                    .text_color(tokens.text_muted)
                    .child(line),
            )
        })
        .into_any_element()
}

fn scan_phase_label(strings: &Strings, phase: LeftoverScanPhase) -> String {
    match phase {
        LeftoverScanPhase::Discovering => strings.scan_phase_discovering.clone(),
        LeftoverScanPhase::SearchingRegistry => strings.scan_phase_registry.clone(),
        LeftoverScanPhase::ScanningFiles => strings.scan_phase_files.clone(),
        LeftoverScanPhase::ScanningRegistry => strings.scan_phase_registry_snapshot.clone(),
        LeftoverScanPhase::Evaluating => strings.scan_phase_evaluating.clone(),
    }
}

fn scan_progress_percent(progress: &LeftoverScanProgress) -> f32 {
    let phase_count = progress.phase_count.max(1) as f32;
    let phase_index = progress
        .phase_index
        .min(progress.phase_count.saturating_sub(1)) as f32;
    let local = if progress.total_units > 0 {
        progress.completed_units.min(progress.total_units) as f32 / progress.total_units as f32
    } else {
        0.
    };
    ((phase_index + local) / phase_count * 100.).clamp(0., 100.)
}

fn render_scan_progress_body(
    progress: &LeftoverScanProgress,
    cancelling: bool,
    strings: &'static Strings,
    tokens: &theme::Tokens,
) -> AnyElement {
    let phase_label = scan_phase_label(strings, progress.phase);
    let unit_line = if progress.total_units > 0 {
        let template = match progress.phase {
            LeftoverScanPhase::Discovering => Some(&strings.scan_progress_locations),
            LeftoverScanPhase::SearchingRegistry => Some(&strings.scan_progress_registry),
            LeftoverScanPhase::ScanningFiles | LeftoverScanPhase::ScanningRegistry => {
                Some(&strings.scan_progress_snapshot)
            }
            LeftoverScanPhase::Evaluating => None,
        };
        template.map(|template| {
            Strings::fill(
                template,
                &[
                    ("completed", &progress.completed_units.to_string()),
                    ("total", &progress.total_units.to_string()),
                ],
            )
        })
    } else {
        None
    };
    v_flex()
        .id("scan-progress")
        .test_support()
        .w_full()
        .gap(metrics::SPACE_3)
        .child(
            div()
                .id("scan-progress-stage")
                .test_support()
                .text_size(metrics::FONT_MD)
                .font_semibold()
                .text_color(tokens.text)
                .child(phase_label.clone()),
        )
        .child(progress_meter(
            "scan-progress-bar",
            scan_progress_percent(progress),
            tokens.accent,
            phase_label,
        ))
        .when(cancelling, |this| {
            this.child(
                div()
                    .text_size(metrics::FONT_SM)
                    .text_color(tokens.text_muted)
                    .child(strings.scan_progress_cancelling_body.clone()),
            )
        })
        .when(cancelling, |this| {
            this.child(
                div()
                    .id("scan-progress-cancelling")
                    .test_support()
                    .text_size(metrics::FONT_SM)
                    .font_semibold()
                    .text_color(tokens.warning)
                    .child(strings.scan_cancelling.clone()),
            )
        })
        .child(
            v_flex()
                .id("scan-progress-facts")
                .test_support()
                .w_full()
                .gap(metrics::SPACE_1)
                .when_some(unit_line, |this, line| {
                    this.child(fact_line("scan-progress-units", line, tokens))
                })
                .when(progress.entries_examined > 0, |this| {
                    this.child(fact_line(
                        "scan-progress-entries",
                        Strings::fill(
                            &strings.scan_progress_entries,
                            &[("count", &progress.entries_examined.to_string())],
                        ),
                        tokens,
                    ))
                })
                .when(progress.candidates_found > 0, |this| {
                    this.child(fact_line(
                        "scan-progress-candidates",
                        Strings::fill(
                            &strings.scan_progress_candidates,
                            &[("count", &progress.candidates_found.to_string())],
                        ),
                        tokens,
                    ))
                }),
        )
        .into_any_element()
}

fn broken_ref_phase_label(strings: &Strings, phase: BrokenRefScanPhase) -> String {
    match phase {
        BrokenRefScanPhase::UserPath => strings.cleanup_broken_phase_user_path.clone(),
        BrokenRefScanPhase::ShellVerbs => strings.cleanup_broken_phase_shell.clone(),
        BrokenRefScanPhase::UrlProtocols => strings.cleanup_broken_phase_url.clone(),
        BrokenRefScanPhase::FirewallRules => strings.cleanup_broken_phase_firewall.clone(),
        BrokenRefScanPhase::Verifying => strings.cleanup_broken_phase_verifying.clone(),
    }
}

fn render_broken_ref_scan_progress_body(
    progress: &BrokenRefScanProgress,
    cancelling: bool,
    strings: &'static Strings,
    tokens: &theme::Tokens,
) -> AnyElement {
    let phase_label = broken_ref_phase_label(strings, progress.phase);
    v_flex()
        .id("broken-ref-progress")
        .test_support()
        .w_full()
        .gap(metrics::SPACE_3)
        .child(
            div()
                .id("broken-ref-progress-stage")
                .test_support()
                .text_size(metrics::FONT_MD)
                .font_semibold()
                .text_color(tokens.text)
                .child(phase_label.clone()),
        )
        .child(indeterminate_progress_meter(
            "broken-ref-progress-bar",
            tokens.accent,
            phase_label,
        ))
        .when(cancelling, |this| {
            this.child(
                div()
                    .text_size(metrics::FONT_SM)
                    .text_color(tokens.text_muted)
                    .child(strings.scan_progress_cancelling_body.clone()),
            )
        })
        .when(cancelling, |this| {
            this.child(
                div()
                    .id("broken-ref-progress-cancelling")
                    .test_support()
                    .text_size(metrics::FONT_SM)
                    .font_semibold()
                    .text_color(tokens.warning)
                    .child(strings.scan_cancelling.clone()),
            )
        })
        .child(
            v_flex()
                .id("broken-ref-progress-facts")
                .test_support()
                .w_full()
                .gap(metrics::SPACE_1)
                .when(progress.entries_checked > 0, |this| {
                    this.child(fact_line(
                        "broken-ref-progress-checked",
                        Strings::fill(
                            &strings.cleanup_broken_progress_checked,
                            &[("count", &progress.entries_checked.to_string())],
                        ),
                        tokens,
                    ))
                })
                .when(progress.candidates_found > 0, |this| {
                    this.child(fact_line(
                        "broken-ref-progress-found",
                        Strings::fill(
                            &strings.cleanup_broken_progress_found,
                            &[("count", &progress.candidates_found.to_string())],
                        ),
                        tokens,
                    ))
                }),
        )
        .into_any_element()
}

fn runtime_progress_percent(progress: &RuntimeAnalysisProgress) -> f32 {
    if progress.total == 0 {
        0.
    } else {
        (progress.completed.min(progress.total) as f32 / progress.total as f32 * 100.)
            .clamp(0., 100.)
    }
}

fn render_runtime_analysis_progress_body(
    progress: &RuntimeAnalysisProgress,
    cancelling: bool,
    strings: &'static Strings,
    tokens: &theme::Tokens,
) -> AnyElement {
    let title = strings.cleanup_runtimes_scan_title.clone();
    v_flex()
        .id("runtime-progress")
        .test_support()
        .w_full()
        .gap(metrics::SPACE_3)
        .child(
            div()
                .id("runtime-progress-stage")
                .test_support()
                .text_size(metrics::FONT_MD)
                .font_semibold()
                .text_color(tokens.text)
                .child(title.clone()),
        )
        .child(progress_meter(
            "runtime-progress-bar",
            runtime_progress_percent(progress),
            tokens.accent,
            title,
        ))
        .when(cancelling, |this| {
            this.child(
                div()
                    .text_size(metrics::FONT_SM)
                    .text_color(tokens.text_muted)
                    .child(strings.scan_progress_cancelling_body.clone()),
            )
        })
        .when(cancelling, |this| {
            this.child(
                div()
                    .id("runtime-progress-cancelling")
                    .test_support()
                    .text_size(metrics::FONT_SM)
                    .font_semibold()
                    .text_color(tokens.warning)
                    .child(strings.scan_cancelling.clone()),
            )
        })
        .child(
            v_flex()
                .id("runtime-progress-facts")
                .test_support()
                .w_full()
                .gap(metrics::SPACE_1)
                .when(progress.total > 0, |this| {
                    this.child(fact_line(
                        "runtime-progress-apps",
                        Strings::fill(
                            &strings.cleanup_runtimes_progress_apps,
                            &[
                                ("completed", &progress.completed.to_string()),
                                ("total", &progress.total.to_string()),
                            ],
                        ),
                        tokens,
                    ))
                })
                .when(progress.files_scanned > 0, |this| {
                    this.child(fact_line(
                        "runtime-progress-files",
                        Strings::fill(
                            &strings.cleanup_runtimes_progress_files,
                            &[("count", &progress.files_scanned.to_string())],
                        ),
                        tokens,
                    ))
                }),
        )
        .into_any_element()
}

fn leftover_cleanup_failure_text(error: &str, strings: &Strings) -> String {
    if error == AppError::OccupancyBlocked.to_string() {
        strings.leftover_cleanup_error_occupied.clone()
    } else {
        Strings::fill(&strings.leftover_cleanup_error, &[("detail", error)])
    }
}

fn cleanup_cancelled_message(cancellation: &CleanupCancellation, strings: &Strings) -> String {
    if cancellation.mode == CleanupMode::Permanent {
        if cancellation.completed_targets == 0 {
            return strings.leftover_cleanup_cancelled_permanent_nothing.clone();
        }
        return Strings::fill(
            &strings.leftover_cleanup_cancelled_permanent_partial,
            &[
                ("completed", &cancellation.completed_targets.to_string()),
                ("total", &cancellation.total_targets.to_string()),
            ],
        );
    }
    if !cancellation.rolled_back {
        return Strings::fill(
            &strings.leftover_cleanup_cancelled_incomplete,
            &[
                ("completed", &cancellation.completed_targets.to_string()),
                ("total", &cancellation.total_targets.to_string()),
            ],
        );
    }
    if cancellation.completed_targets == 0 {
        return strings.leftover_cleanup_cancelled_nothing_moved.clone();
    }
    Strings::fill(
        &strings.leftover_cleanup_cancelled_rolled_back,
        &[
            ("completed", &cancellation.completed_targets.to_string()),
            ("total", &cancellation.total_targets.to_string()),
        ],
    )
}

fn cleanup_history_kind(
    app_name: &str,
    result: &Result<CleanupOutcome, String>,
) -> Option<HistoryKind> {
    let app_name = (app_name != unis_core::GLOBAL_SCAN_APP_NAME && !app_name.trim().is_empty())
        .then(|| app_name.to_string());
    match result {
        Ok(CleanupOutcome::Completed {
            manifest,
            skipped_targets,
            blocked_targets,
        }) => Some(HistoryKind::Cleanup {
            app_name,
            backup_id: Some(manifest.id.clone()),
            quarantined_targets: manifest.entries.len(),
            permanently_deleted_targets: 0,
            skipped_targets: *skipped_targets + blocked_targets.len(),
            cancelled: false,
            rolled_back: false,
        }),
        Ok(CleanupOutcome::Deleted {
            deleted_targets,
            skipped_targets,
            blocked_targets,
        }) => Some(HistoryKind::Cleanup {
            app_name,
            backup_id: None,
            quarantined_targets: 0,
            permanently_deleted_targets: *deleted_targets,
            skipped_targets: *skipped_targets + blocked_targets.len(),
            cancelled: false,
            rolled_back: false,
        }),
        Ok(CleanupOutcome::Blocked { blocked_targets }) => Some(HistoryKind::Cleanup {
            app_name,
            backup_id: None,
            quarantined_targets: 0,
            permanently_deleted_targets: 0,
            skipped_targets: blocked_targets.len(),
            cancelled: false,
            rolled_back: false,
        }),
        Ok(CleanupOutcome::Cancelled(cancellation)) => Some(HistoryKind::Cleanup {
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
        Ok(CleanupOutcome::NothingToDo) | Err(_) => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HistoryTone {
    Success,
    Warning,
    Danger,
    Neutral,
}

struct HistoryEntrySummary {
    title: String,
    kind: String,
    timestamp: String,
    status: String,
    tone: HistoryTone,
    detail: String,
    notes: Vec<String>,
    restore_backup: Option<String>,
}

fn history_tone_colors(tone: HistoryTone, tokens: &theme::Tokens) -> (Hsla, Hsla) {
    match tone {
        HistoryTone::Success => (tokens.success_subtle, tokens.success),
        HistoryTone::Warning => (tokens.warning_subtle, tokens.warning),
        HistoryTone::Danger => (tokens.danger_subtle, tokens.danger),
        HistoryTone::Neutral => (tokens.muted, tokens.text_muted),
    }
}

fn history_notice(
    id: &'static str,
    icon: IconName,
    color: Hsla,
    message: String,
    tokens: &theme::Tokens,
) -> AnyElement {
    h_flex()
        .id(id)
        .test_support()
        .w_full()
        .items_start()
        .gap(metrics::SPACE_2)
        .rounded(metrics::RADIUS_MD)
        .border_1()
        .border_color(tokens.border)
        .bg(tokens.muted)
        .px(metrics::SPACE_3)
        .py(metrics::SPACE_2)
        .child(
            Icon::new(icon)
                .with_size(metrics::ICON_SM)
                .flex_shrink_0()
                .text_color(color),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(metrics::FONT_SM)
                .text_color(tokens.text)
                .child(message),
        )
        .into_any_element()
}

fn summarize_history_entry(
    entry: &HistoryEntry,
    strings: &'static Strings,
    utc_offset_seconds: i64,
) -> HistoryEntrySummary {
    let timestamp = format_local_timestamp(entry.timestamp, utc_offset_seconds);
    match &entry.kind {
        HistoryKind::Uninstall {
            app_name,
            receipt,
            error,
            rechecked_at,
            ..
        } => {
            let title = if app_name.trim().is_empty() {
                strings.backup_unknown_app.clone()
            } else {
                app_name.clone()
            };
            let mut notes = Vec::new();
            if let Some(receipt) = receipt
                && let Some(code) = receipt.exit_code
            {
                notes.push(Strings::fill(
                    &strings.history_exit_code,
                    &[("code", &code.to_string())],
                ));
            }
            let (status, tone, detail) = match (receipt, error) {
                (Some(receipt), _) => match receipt.outcome {
                    ExitOutcome::Success | ExitOutcome::SuccessRebootRequired => {
                        match receipt.verification.state {
                            RemovalState::ConfirmedRemoved => (
                                strings.history_status_removed.clone(),
                                HistoryTone::Success,
                                strings.history_uninstall_removed_detail.clone(),
                            ),
                            RemovalState::RebootPending => (
                                strings.history_status_reboot_pending.clone(),
                                HistoryTone::Warning,
                                strings.history_uninstall_reboot_detail.clone(),
                            ),
                            RemovalState::StillPresent => (
                                strings.history_status_still_present.clone(),
                                HistoryTone::Warning,
                                strings.history_uninstall_still_detail.clone(),
                            ),
                            RemovalState::Unknown => (
                                strings.history_status_unknown.clone(),
                                HistoryTone::Neutral,
                                strings.history_uninstall_unknown_detail.clone(),
                            ),
                        }
                    }
                    ExitOutcome::UserCancelled | ExitOutcome::WaitCancelled => (
                        strings.history_status_cancelled.clone(),
                        HistoryTone::Neutral,
                        strings.history_uninstall_cancelled_detail.clone(),
                    ),
                    ExitOutcome::TimedOut => (
                        strings.history_status_timed_out.clone(),
                        HistoryTone::Danger,
                        strings.history_uninstall_timed_out_detail.clone(),
                    ),
                    ExitOutcome::Failed => (
                        strings.history_status_failed.clone(),
                        HistoryTone::Danger,
                        strings.history_uninstall_failed_detail.clone(),
                    ),
                },
                (None, Some(error)) => (
                    strings.history_status_failed.clone(),
                    HistoryTone::Danger,
                    Strings::fill(
                        &strings.history_uninstall_error_detail,
                        &[("detail", error)],
                    ),
                ),
                (None, None) => (
                    strings.history_status_unknown.clone(),
                    HistoryTone::Neutral,
                    strings.history_uninstall_unknown_detail.clone(),
                ),
            };
            if let Some(rechecked_at) = rechecked_at {
                notes.push(Strings::fill(
                    &strings.history_rechecked_at,
                    &[(
                        "time",
                        &format_local_timestamp(*rechecked_at, utc_offset_seconds),
                    )],
                ));
            }
            HistoryEntrySummary {
                title,
                kind: strings.history_kind_uninstall.clone(),
                timestamp,
                status,
                tone,
                detail,
                notes,
                restore_backup: None,
            }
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
            let title = app_name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| strings.history_kind_cleanup.clone());
            let (status, tone, detail) = if *cancelled {
                (
                    strings.history_status_cancelled.clone(),
                    if *rolled_back {
                        HistoryTone::Neutral
                    } else {
                        HistoryTone::Warning
                    },
                    if *rolled_back {
                        strings.history_cleanup_cancelled_rolled_back.clone()
                    } else {
                        strings.history_cleanup_cancelled_incomplete.clone()
                    },
                )
            } else if *quarantined_targets > 0 {
                let id = backup_id.as_deref().unwrap_or("-");
                let detail = if *skipped_targets > 0 {
                    Strings::fill(
                        &strings.history_cleanup_backup_skipped_detail,
                        &[
                            ("count", &quarantined_targets.to_string()),
                            ("id", id),
                            ("skipped", &skipped_targets.to_string()),
                        ],
                    )
                } else {
                    Strings::fill(
                        &strings.history_cleanup_backup_detail,
                        &[("count", &quarantined_targets.to_string()), ("id", id)],
                    )
                };
                (
                    Strings::fill(
                        &strings.history_status_quarantined,
                        &[("count", &quarantined_targets.to_string())],
                    ),
                    HistoryTone::Success,
                    detail,
                )
            } else {
                let detail = if *skipped_targets > 0 {
                    Strings::fill(
                        &strings.history_cleanup_permanent_skipped_detail,
                        &[
                            ("count", &permanently_deleted_targets.to_string()),
                            ("skipped", &skipped_targets.to_string()),
                        ],
                    )
                } else {
                    Strings::fill(
                        &strings.history_cleanup_permanent_detail,
                        &[("count", &permanently_deleted_targets.to_string())],
                    )
                };
                (
                    Strings::fill(
                        &strings.history_status_permanent,
                        &[("count", &permanently_deleted_targets.to_string())],
                    ),
                    HistoryTone::Warning,
                    detail,
                )
            };
            HistoryEntrySummary {
                title,
                kind: strings.history_kind_cleanup.clone(),
                timestamp,
                status,
                tone,
                detail,
                notes: Vec::new(),
                restore_backup: entry.restorable_backup().map(str::to_string),
            }
        }
        HistoryKind::Restore {
            backup_id,
            restored_targets,
            overwritten_targets,
            selected,
        } => {
            let detail = if *selected {
                Strings::fill(
                    &strings.history_restore_selected_detail,
                    &[
                        ("selected", &restored_targets.to_string()),
                        ("id", backup_id),
                        ("overwritten", &overwritten_targets.to_string()),
                    ],
                )
            } else {
                Strings::fill(
                    &strings.history_restore_detail,
                    &[
                        ("count", &restored_targets.to_string()),
                        ("id", backup_id),
                        ("overwritten", &overwritten_targets.to_string()),
                    ],
                )
            };
            HistoryEntrySummary {
                title: strings.history_restore_title.clone(),
                kind: strings.history_kind_restore.clone(),
                timestamp,
                status: strings.history_status_completed.clone(),
                tone: HistoryTone::Success,
                detail,
                notes: Vec::new(),
                restore_backup: None,
            }
        }
    }
}

fn uninstall_result_copy(
    app_name: &str,
    result: &UninstallResult,
    strings: &Strings,
) -> (NoticeTone, String, String) {
    match result.outcome {
        ExitOutcome::Success => (
            NoticeTone::Success,
            strings.uninstall_result_title_success.clone(),
            Strings::fill(&strings.uninstall_result_body_success, &[("app", app_name)]),
        ),
        ExitOutcome::SuccessRebootRequired => (
            NoticeTone::Warning,
            strings.uninstall_result_title_reboot.clone(),
            Strings::fill(
                &strings.uninstall_result_body_reboot,
                &[
                    ("app", app_name),
                    ("code", &result.exit_code.unwrap_or(3010).to_string()),
                ],
            ),
        ),
        ExitOutcome::UserCancelled => (
            NoticeTone::Info,
            strings.uninstall_result_title_cancelled.clone(),
            Strings::fill(
                &strings.uninstall_result_body_cancelled,
                &[("app", app_name)],
            ),
        ),
        ExitOutcome::WaitCancelled => (
            NoticeTone::Warning,
            strings.uninstall_result_title_wait_cancelled.clone(),
            Strings::fill(
                &strings.uninstall_result_body_wait_cancelled,
                &[("app", app_name)],
            ),
        ),
        ExitOutcome::TimedOut => (
            NoticeTone::Warning,
            strings.uninstall_result_title_timeout.clone(),
            Strings::fill(&strings.uninstall_result_body_timeout, &[("app", app_name)]),
        ),
        ExitOutcome::Failed => {
            let body = match result.exit_code {
                Some(code) => Strings::fill(
                    &strings.uninstall_result_body_failed,
                    &[("app", app_name), ("code", &code.to_string())],
                ),
                None => Strings::fill(
                    &strings.uninstall_result_body_failed_unknown,
                    &[("app", app_name)],
                ),
            };
            (
                NoticeTone::Error,
                strings.uninstall_result_title_failed.clone(),
                body,
            )
        }
    }
}

/// The consequence of cancelling, stated next to the cancel action and in its tooltip.
fn cancel_effect_copy(effect: CancelEffect, strings: &Strings) -> String {
    match effect {
        CancelEffect::Scan => strings.scan_progress_body.clone(),
        CancelEffect::UninstallWait => strings.task_cancel_effect_uninstall.clone(),
        CancelEffect::CleanupBackup => strings.task_cancel_effect_cleanup_backup.clone(),
        CancelEffect::CleanupPermanent => strings.task_cancel_effect_cleanup_permanent.clone(),
        CancelEffect::NotCancellable => strings.task_cancel_effect_not_cancellable.clone(),
    }
}

fn task_cancel_label(stage: &TaskStage, cancelling: bool, strings: &Strings) -> String {
    match stage {
        TaskStage::Scan(_) | TaskStage::BrokenRefScan(_) | TaskStage::RuntimeAnalysis(_) => {
            if cancelling {
                strings.scan_cancelling.clone()
            } else {
                strings.scan_cancel.clone()
            }
        }
        TaskStage::Uninstall { .. } => {
            if cancelling {
                strings.uninstall_cancelling.clone()
            } else {
                strings.uninstall_cancel_wait.clone()
            }
        }
        TaskStage::Cleanup {
            mode: CleanupMode::Permanent,
            ..
        } => {
            if cancelling {
                strings.leftover_cleaning_cancelling_permanent.clone()
            } else {
                strings.leftover_cancel_cleaning.clone()
            }
        }
        TaskStage::Cleanup { .. } => {
            if cancelling {
                strings.leftover_cleaning_cancelling.clone()
            } else {
                strings.leftover_cancel_cleaning.clone()
            }
        }
        TaskStage::BackupRestore { .. }
        | TaskStage::BackupDelete { .. }
        | TaskStage::AppxRemove { .. } => String::new(),
        TaskStage::BatchUninstall { .. } => {
            if cancelling {
                strings.uninstall_cancelling.clone()
            } else {
                strings.uninstall_cancel_wait.clone()
            }
        }
    }
}

fn task_cancel_button_id(stage: &TaskStage) -> &'static str {
    match stage {
        TaskStage::Scan(_) => "scan-progress-cancel",
        TaskStage::BrokenRefScan(_) => "broken-ref-progress-cancel",
        TaskStage::RuntimeAnalysis(_) => "runtime-progress-cancel",
        TaskStage::Uninstall { .. } => "uninstall-progress-cancel",
        TaskStage::Cleanup { .. } => "cleanup-progress-cancel",
        TaskStage::BackupRestore { .. } => "restore-progress-cancel",
        TaskStage::BackupDelete { .. } => "delete-progress-cancel",
        TaskStage::AppxRemove { .. } => "appx-remove-cancel-noop",
        TaskStage::BatchUninstall { .. } => "batch-progress-cancel",
    }
}

fn cleanup_mode_label(mode: CleanupMode, strings: &Strings) -> String {
    match mode {
        CleanupMode::Backup => strings.task_mode_backup.clone(),
        CleanupMode::Permanent => strings.task_mode_permanent.clone(),
    }
}

fn uninstall_stage_label(stage: UninstallProgress, strings: &Strings) -> String {
    match stage {
        UninstallProgress::CapturingBaseline => strings.uninstall_stage_capturing_snapshot.clone(),
        UninstallProgress::ProcessStarted { .. } => strings.uninstall_stage_waiting_exit.clone(),
        UninstallProgress::State(state) => match state {
            JobState::Queued | JobState::Preparing => strings.uninstall_stage_preparing.clone(),
            JobState::Elevating => strings.uninstall_stage_elevating.clone(),
            JobState::Running => strings.uninstall_stage_running.clone(),
            JobState::WaitingExit
            | JobState::Succeeded
            | JobState::Failed
            | JobState::Cancelled => strings.uninstall_stage_waiting_exit.clone(),
        },
    }
}

fn cleanup_stage_label(phase: CleanupPhase, strings: &Strings) -> String {
    match phase {
        CleanupPhase::CheckingOccupancy => strings.leftover_cleaning_stage_occupancy.clone(),
        CleanupPhase::Capturing => strings.leftover_cleaning_stage_capturing.clone(),
        CleanupPhase::Finalizing => strings.leftover_cleaning_stage_finalizing.clone(),
        CleanupPhase::Deleting => strings.leftover_cleaning_stage_deleting.clone(),
    }
}

fn task_strip_summary(stage: &TaskStage, cancelling: bool, strings: &Strings) -> String {
    if cancelling {
        return task_cancel_label(stage, true, strings);
    }
    match stage {
        TaskStage::Scan(progress) => {
            let phase = scan_phase_label(strings, progress.phase);
            if progress.total_units > 0 {
                let completed = progress.completed_units.min(progress.total_units);
                format!("{phase} · {completed}/{}", progress.total_units)
            } else {
                phase
            }
        }
        TaskStage::BrokenRefScan(progress) => {
            let phase = broken_ref_phase_label(strings, progress.phase);
            if progress.entries_checked > 0 {
                format!(
                    "{phase} · {}",
                    Strings::fill(
                        &strings.cleanup_broken_progress_checked,
                        &[("count", &progress.entries_checked.to_string())],
                    )
                )
            } else {
                phase
            }
        }
        TaskStage::RuntimeAnalysis(progress) => {
            let title = strings.cleanup_runtimes_scan_title.clone();
            if progress.total > 0 {
                format!(
                    "{title} · {}/{}",
                    progress.completed.min(progress.total),
                    progress.total
                )
            } else {
                title
            }
        }
        TaskStage::Uninstall { stage, pid } => {
            let label = uninstall_stage_label(*stage, strings);
            match pid {
                Some(pid) => format!("{label} · PID {pid}"),
                None => label,
            }
        }
        TaskStage::Cleanup { progress, mode } => {
            let label = cleanup_stage_label(progress.phase, strings);
            let count =
                progress.phase != CleanupPhase::CheckingOccupancy && progress.total_targets > 0;
            if count {
                let completed = progress.completed_targets.min(progress.total_targets);
                let detail = if *mode == CleanupMode::Permanent {
                    strings.leftover_cleaning_progress_deleted.clone()
                } else {
                    strings.leftover_cleaning_progress_count.clone()
                };
                let detail = Strings::fill(
                    &detail,
                    &[
                        ("completed", &completed.to_string()),
                        ("total", &progress.total_targets.to_string()),
                    ],
                );
                format!("{label} · {detail}")
            } else {
                label
            }
        }
        TaskStage::BackupRestore { target_count, .. } => Strings::fill(
            &strings.restore_confirm_body,
            &[("count", &target_count.to_string())],
        ),
        TaskStage::BackupDelete { .. } => strings.delete_running_body.clone(),
        TaskStage::AppxRemove { app_name, .. } => app_name.clone(),
        TaskStage::BatchUninstall {
            current_index,
            total,
            current_app,
        } => format!("{}/{} · {}", current_index + 1, total, current_app),
    }
}

fn installed_app_cell_text(app: &InstalledApp, col: usize, strings: &Strings) -> String {
    let missing = || strings.table_missing.clone();
    match col {
        0 => app.name.clone(),
        1 => app.publisher.clone().unwrap_or_else(missing),
        2 => app.version.clone().unwrap_or_else(missing),
        3 => app
            .estimated_size_kb
            .map(format_size_kb)
            .unwrap_or_else(missing),
        _ => app
            .install_date
            .as_deref()
            .and_then(format_install_date)
            .unwrap_or_else(missing),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_table_row_exit(
    exit: &TableRowExit,
    opacity: f32,
    top: Pixels,
    column_widths: [u16; 5],
    icons: &BTreeMap<String, Arc<RenderImage>>,
    strings: &'static Strings,
    tokens: &theme::Tokens,
    cx: &App,
) -> AnyElement {
    let cell_width = |col: usize| px(f32::from(column_widths[col]));
    h_flex()
        .absolute()
        .left_0()
        .right_0()
        .top(top)
        .h(metrics::TABLE_ROW_HEIGHT)
        .items_center()
        .overflow_hidden()
        .bg(if exit.selected {
            tokens.accent_subtle
        } else {
            tokens.surface
        })
        .opacity(opacity)
        .when(exit.selected, |this| {
            this.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(metrics::TABLE_SELECTION_MARKER)
                    .bg(tokens.accent),
            )
        })
        .child(
            h_flex()
                .w(cell_width(0))
                .h_full()
                .flex_shrink_0()
                .items_center()
                .gap(metrics::SPACE_2)
                .overflow_hidden()
                .px(metrics::TABLE_CELL_PAD_X)
                .child(app_icon(
                    &exit.app.name,
                    icons.get(&exit.app.id),
                    metrics::AVATAR_SM,
                    cx,
                ))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_size(metrics::FONT_MD)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .child(exit.app.name.clone()),
                )
                .when(exit.app.system_component, |this| {
                    this.child(flag_badge(
                        strings.badge_system_component.clone(),
                        tokens.warning,
                        tokens.muted,
                    ))
                })
                .when(exit.app.is_update, |this| {
                    this.child(flag_badge(
                        strings.badge_update.clone(),
                        tokens.warning,
                        tokens.muted,
                    ))
                }),
        )
        .children((1..5).map(|col| {
            h_flex()
                .w(cell_width(col))
                .h_full()
                .flex_shrink_0()
                .items_center()
                .overflow_hidden()
                .px(metrics::TABLE_CELL_PAD_X)
                .min_w_0()
                .text_size(metrics::FONT_MD)
                .text_color(tokens.text_muted)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(installed_app_cell_text(&exit.app, col, strings)),
                )
        }))
        .into_any_element()
}

fn modal_scroll_body(
    content: AnyElement,
    _tokens: &theme::Tokens,
    handle: ScrollHandle,
    smooth: bool,
) -> AnyElement {
    let scroll_handle = handle.clone();
    v_flex()
        .id("modal-scroll-body")
        .test_support()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(SmoothScroll::new(
            "modal-smooth-scroll",
            handle.clone(),
            v_flex()
                .id("modal-scroll-area")
                .flex_1()
                .min_h_0()
                .h_full()
                .w_full()
                .track_scroll(&scroll_handle)
                .overflow_y_scroll()
                .vertical_scrollbar(&scroll_handle)
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_4)
                .child(content),
            smooth,
        ))
        .into_any_element()
}

fn uninstall_guide_step(
    id: &'static str,
    marker: &'static str,
    title: String,
    body: String,
    tokens: &theme::Tokens,
) -> AnyElement {
    v_flex()
        .id(id)
        .test_support()
        .w_full()
        .gap(metrics::SPACE_1)
        .rounded(metrics::RADIUS_MD)
        .border_1()
        .border_color(tokens.border)
        .bg(tokens.muted)
        .px(metrics::SPACE_3)
        .py(metrics::SPACE_2)
        .child(
            h_flex()
                .items_center()
                .gap(metrics::SPACE_2)
                .child(pill(marker.to_string(), tokens.accent, tokens.surface))
                .child(
                    div()
                        .text_size(metrics::FONT_SM)
                        .font_semibold()
                        .text_color(tokens.text)
                        .child(title),
                ),
        )
        .child(
            div()
                .text_size(metrics::FONT_XS)
                .text_color(tokens.text_muted)
                .child(body),
        )
        .into_any_element()
}

fn receipt_verification_copy(receipt: &UninstallReceipt, strings: &'static Strings) -> String {
    let state = match receipt.verification.state {
        RemovalState::ConfirmedRemoved => strings.receipt_state_confirmed_removed.as_str(),
        RemovalState::RebootPending => strings.receipt_state_reboot_pending.as_str(),
        RemovalState::StillPresent => strings.receipt_state_still_present.as_str(),
        RemovalState::Unknown => strings.receipt_state_unknown.as_str(),
    };
    let registration = match receipt.verification.registration_present {
        Some(false) => strings.receipt_registration_removed.as_str(),
        Some(true) => strings.receipt_registration_present.as_str(),
        None => strings.receipt_registration_unknown.as_str(),
    };
    let installation = match receipt.verification.installation_present {
        Some(false) => strings.receipt_installation_removed.as_str(),
        Some(true) => strings.receipt_installation_present.as_str(),
        None => strings.receipt_installation_unknown.as_str(),
    };
    Strings::fill(
        &strings.receipt_verification,
        &[
            ("state", state),
            ("registration", registration),
            ("installation", installation),
        ],
    )
}

fn receipt_lines(receipt: &UninstallReceipt, strings: &'static Strings) -> Vec<String> {
    let mut lines = vec![receipt_verification_copy(receipt, strings)];
    if let Some(backup_id) = &receipt.cleanup.backup_id {
        lines.push(Strings::fill(
            &strings.receipt_quarantined,
            &[
                ("count", &receipt.cleanup.quarantined_targets.to_string()),
                ("backup", backup_id),
            ],
        ));
    }
    let mut has_permanent = false;
    for change in &receipt.irreversible_changes {
        match change {
            IrreversibleChange::VendorUninstaller => {
                lines.push(strings.receipt_vendor_irreversible.clone());
            }
            IrreversibleChange::PermanentCleanup { targets } => {
                has_permanent = true;
                lines.push(Strings::fill(
                    &strings.receipt_permanent_deleted,
                    &[("count", &targets.to_string())],
                ));
            }
        }
    }
    if receipt.cleanup.backup_id.is_none() && !has_permanent {
        lines.push(strings.receipt_no_cleanup.clone());
    }
    lines
}

fn render_receipt(
    id: &'static str,
    receipt: &UninstallReceipt,
    strings: &'static Strings,
    tokens: &theme::Tokens,
) -> AnyElement {
    v_flex()
        .id(id)
        .test_support()
        .w_full()
        .gap(px(2.))
        .rounded(metrics::RADIUS_MD)
        .border_1()
        .border_color(tokens.border)
        .bg(tokens.muted)
        .px(metrics::SPACE_3)
        .py(metrics::SPACE_2)
        .child(
            div()
                .text_size(metrics::FONT_XS)
                .font_semibold()
                .text_color(tokens.text)
                .child(strings.receipt_title.clone()),
        )
        .children(receipt_lines(receipt, strings).into_iter().map(|line| {
            div()
                .text_size(metrics::FONT_XS)
                .text_color(tokens.text_muted)
                .child(line)
        }))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn modal_frame(
    title: String,
    icon: IconName,
    color: Hsla,
    tokens: &theme::Tokens,
    closable: bool,
    close_label: String,
    body: AnyElement,
    footer: AnyElement,
    cx: &mut Context<InventoryView>,
) -> AnyElement {
    v_flex()
        .size_full()
        .min_h_0()
        .child(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap(metrics::SPACE_2)
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_4)
                .border_b_1()
                .border_color(tokens.border)
                .child(
                    Icon::new(icon)
                        .with_size(metrics::ICON_MD)
                        .text_color(color),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(metrics::FONT_XL)
                        .font_semibold()
                        .truncate()
                        .child(title),
                )
                .when(closable, |this| {
                    this.child(
                        Button::new("modal-close")
                            .ghost()
                            .small()
                            .icon(IconName::X)
                            .accessibility_label(close_label)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                            ),
                    )
                }),
        )
        .child(body)
        .child(
            h_flex()
                .flex_shrink_0()
                .w_full()
                .justify_end()
                .gap(metrics::SPACE_2)
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_4)
                .border_t_1()
                .border_color(tokens.border)
                .child(footer),
        )
        .into_any_element()
}

fn option_accessibility_label(label: &str, disabled_reason: Option<&str>) -> String {
    match disabled_reason.filter(|reason| !reason.is_empty()) {
        Some(reason) => format!("{label}. {reason}"),
        None => label.to_string(),
    }
}

fn base_palette_label(preference: BasePalettePreference, strings: &Strings) -> String {
    match preference {
        BasePalettePreference::Neutral => strings.base_palette_neutral.clone(),
        BasePalettePreference::Cool => strings.base_palette_cool.clone(),
        BasePalettePreference::Warm => strings.base_palette_warm.clone(),
        BasePalettePreference::Sage => strings.base_palette_sage.clone(),
        BasePalettePreference::Custom(color) => {
            format!("{} ({color})", strings.base_palette_custom)
        }
    }
}

fn theme_preference_label(preference: ThemePreference, strings: &Strings) -> String {
    match preference {
        ThemePreference::System => strings.theme_system.clone(),
        ThemePreference::Light => strings.theme_light.clone(),
        ThemePreference::Dark => strings.theme_dark.clone(),
    }
}

fn accent_preference_label(preference: AccentPreference, strings: &Strings) -> String {
    match preference {
        AccentPreference::System => strings.accent_system.clone(),
        AccentPreference::Preset(preset) => match preset {
            AccentPreset::Blue => strings.accent_blue.clone(),
            AccentPreset::Teal => strings.accent_teal.clone(),
            AccentPreset::Violet => strings.accent_violet.clone(),
            AccentPreset::Amber => strings.accent_amber.clone(),
            AccentPreset::Rose => strings.accent_rose.clone(),
        },
        AccentPreference::Custom(_) => strings.accent_custom.clone(),
    }
}

fn motion_preference_label(preference: MotionPreference, strings: &Strings) -> String {
    match preference {
        MotionPreference::System => strings.motion_system.clone(),
        MotionPreference::Full => strings.motion_full.clone(),
        MotionPreference::Reduced => strings.motion_reduced.clone(),
        MotionPreference::Off => strings.motion_off.clone(),
    }
}

fn material_reason_label(reason: MaterialUnavailableReason, strings: &Strings) -> String {
    match reason {
        MaterialUnavailableReason::UnsupportedWindowsVersion => {
            strings.material_reason_unsupported_version.clone()
        }
        MaterialUnavailableReason::CompositionDisabled => {
            strings.material_reason_composition.clone()
        }
        MaterialUnavailableReason::RendererUnsupported => strings.material_reason_renderer.clone(),
        MaterialUnavailableReason::TransparencyDisabled => {
            strings.material_reason_transparency.clone()
        }
        MaterialUnavailableReason::HighContrast => strings.material_reason_high_contrast.clone(),
    }
}

fn settings_choice_handler(
    cx: &mut Context<InventoryView>,
    action: impl Fn(&mut InventoryView, &mut Window, &mut Context<InventoryView>) + 'static,
) -> impl Fn(bool, &ClickEvent, &mut Window, &mut App) + 'static {
    let listener = cx.listener(move |this: &mut InventoryView, _: &bool, window, cx| {
        action(this, window, cx);
    });
    move |_checked, _event, window, cx| listener(&true, window, cx)
}

fn settings_preview_palette(
    system: SystemAppearance,
    appearance: AppearanceSettings,
    theme: ThemePreference,
) -> Palette {
    let mut preview_system = system;
    preview_system.high_contrast = None;
    AppearanceSettings {
        theme,
        ..appearance
    }
    .resolve(&preview_system)
    .palette
}

fn settings_base_preview_palette(
    system: SystemAppearance,
    appearance: AppearanceSettings,
    base_palette: BasePalettePreference,
) -> Palette {
    let mut preview_system = system;
    preview_system.high_contrast = None;
    AppearanceSettings {
        base_palette,
        ..appearance
    }
    .resolve(&preview_system)
    .palette
}

fn settings_preview_window(palette: Palette, width: Pixels) -> impl IntoElement {
    let frame = theme::color(palette.background);
    let paper = theme::color(palette.surface);
    let ink = theme::color(palette.text);
    let faint = theme::color(palette.text_muted);
    let accent = theme::color(palette.accent);
    let accent_subtle = theme::color(palette.accent_subtle);
    let bar = |fraction: f32, color: Hsla| {
        div()
            .h(metrics::SPACE_1)
            .w(relative(fraction))
            .rounded(metrics::RADIUS_PILL)
            .bg(color)
    };
    h_flex()
        .w(width)
        .h_full()
        .flex_shrink_0()
        .flex_col()
        .bg(frame)
        .child(
            h_flex()
                .h(metrics::SPACE_4)
                .w_full()
                .flex_shrink_0()
                .items_center()
                .gap(metrics::SPACE_1)
                .px(metrics::SPACE_2)
                .child(
                    div()
                        .size(metrics::SPACE_1)
                        .rounded(metrics::RADIUS_PILL)
                        .bg(accent),
                )
                .child(bar(0.16, faint))
                .child(bar(0.10, faint)),
        )
        .child(
            h_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .gap(metrics::SPACE_1)
                .px(metrics::SPACE_1)
                .pb(metrics::SPACE_1)
                .child(
                    v_flex()
                        .w(metrics::SETTINGS_PREVIEW_SIDEBAR)
                        .h_full()
                        .flex_shrink_0()
                        .rounded(metrics::RADIUS_SM)
                        .bg(paper)
                        .p(metrics::SPACE_1)
                        .gap(metrics::SPACE_1)
                        .child(bar(1.0, faint))
                        .child(bar(0.7, faint))
                        .child(bar(0.85, faint)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .rounded(metrics::RADIUS_SM)
                        .bg(paper)
                        .p(metrics::SPACE_1)
                        .gap(metrics::SPACE_1)
                        .child(
                            h_flex()
                                .w_full()
                                .h(metrics::SPACE_4)
                                .flex_shrink_0()
                                .items_center()
                                .gap(metrics::SPACE_1)
                                .px(metrics::SPACE_1)
                                .rounded(metrics::RADIUS_SM)
                                .bg(accent_subtle)
                                .child(
                                    div()
                                        .size(metrics::SPACE_1)
                                        .rounded(metrics::RADIUS_PILL)
                                        .bg(accent),
                                )
                                .child(bar(0.55, ink)),
                        )
                        .child(bar(0.7, faint))
                        .child(
                            h_flex().flex_1().items_end().justify_end().child(
                                div()
                                    .w(metrics::SPACE_5)
                                    .h(metrics::SPACE_2)
                                    .rounded(metrics::RADIUS_PILL)
                                    .bg(accent),
                            ),
                        ),
                ),
        )
}

fn settings_base_preview(
    palette: Palette,
    seed: Hsla,
    pattern: SurfacePattern,
    width: Pixels,
) -> impl IntoElement {
    let frame = theme::color(palette.background);
    let paper = theme::color(palette.surface);
    let raised = theme::color(palette.raised);
    let muted = theme::color(palette.muted);
    let ink = theme::color(palette.text);
    let faint = theme::color(palette.text_muted);
    let bar = |fraction: f32, color: Hsla| {
        div()
            .h(metrics::SPACE_1)
            .w(relative(fraction))
            .rounded(metrics::RADIUS_PILL)
            .bg(color)
    };
    let background = if pattern == SurfacePattern::Gradient {
        linear_gradient(
            135.,
            linear_color_stop(frame, 0.),
            linear_color_stop(paper, 1.),
        )
    } else {
        solid_background(frame)
    };
    h_flex()
        .w(width)
        .h_full()
        .flex_shrink_0()
        .flex_col()
        .bg(background)
        .child(
            h_flex()
                .h(metrics::SPACE_4)
                .w_full()
                .flex_shrink_0()
                .items_center()
                .gap(metrics::SPACE_1)
                .px(metrics::SPACE_2)
                .child(
                    div()
                        .size(metrics::SPACE_2)
                        .rounded(metrics::RADIUS_PILL)
                        .bg(seed),
                )
                .child(bar(0.18, ink))
                .child(bar(0.10, faint)),
        )
        .child(
            h_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .gap(metrics::SPACE_1)
                .px(metrics::SPACE_1)
                .pb(metrics::SPACE_1)
                .child(
                    v_flex()
                        .w(metrics::SETTINGS_PREVIEW_SIDEBAR)
                        .h_full()
                        .flex_shrink_0()
                        .rounded(metrics::RADIUS_SM)
                        .bg(muted)
                        .p(metrics::SPACE_1)
                        .gap(metrics::SPACE_1)
                        .child(bar(1.0, faint))
                        .child(bar(0.7, faint))
                        .child(bar(0.85, faint)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .rounded(metrics::RADIUS_SM)
                        .bg(paper)
                        .p(metrics::SPACE_1)
                        .gap(metrics::SPACE_1)
                        .child(
                            h_flex()
                                .w_full()
                                .h(metrics::SPACE_4)
                                .flex_shrink_0()
                                .items_center()
                                .gap(metrics::SPACE_1)
                                .px(metrics::SPACE_1)
                                .rounded(metrics::RADIUS_SM)
                                .bg(raised)
                                .child(bar(0.55, ink)),
                        )
                        .child(bar(0.7, faint))
                        .child(
                            h_flex().flex_1().items_end().justify_end().child(
                                div()
                                    .w(metrics::SPACE_5)
                                    .h(metrics::SPACE_2)
                                    .rounded(metrics::RADIUS_SM)
                                    .bg(muted),
                            ),
                        ),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn settings_preview_tile(
    id: &'static str,
    preview_id: &'static str,
    label: String,
    accessibility_label: String,
    selected: bool,
    disabled: bool,
    glyph: Option<IconName>,
    preview: AnyElement,
    width: Pixels,
    preview_height: Pixels,
    tokens: &theme::Tokens,
    on_change: impl Fn(bool, &ClickEvent, &mut Window, &mut App) + 'static,
) -> BaseRadio {
    BaseRadio::new(id)
        .checked(selected)
        .disabled(disabled)
        .accessibility_label(accessibility_label)
        .on_change(on_change)
        .w(width)
        .flex()
        .flex_col()
        .gap(metrics::SPACE_1)
        .rounded(metrics::RADIUS_LG)
        .border_2()
        .border_color(tokens.clear)
        .focus_visible(|style| style.border_color(tokens.focus))
        .p(metrics::SPACE_1)
        .when(!disabled, |this| {
            this.cursor_pointer().hover(|style| style.bg(tokens.hover))
        })
        .child(
            div()
                .id(preview_id)
                .test_support()
                .w_full()
                .h(preview_height)
                .rounded(metrics::RADIUS_MD)
                .border_2()
                .border_color(if selected {
                    tokens.accent
                } else {
                    tokens.clear
                })
                .overflow_hidden()
                .child(preview),
        )
        .child(
            h_flex()
                .h(metrics::SETTINGS_THEME_LABEL_HEIGHT)
                .w_full()
                .items_center()
                .justify_center()
                .gap(metrics::SPACE_1)
                .text_size(metrics::FONT_SM)
                .when(selected && !disabled, |this| {
                    this.font_semibold().text_color(tokens.text)
                })
                .when(!selected || disabled, |this| {
                    this.text_color(tokens.text_muted)
                })
                .when(selected, |this| {
                    this.child(
                        Icon::new(IconName::Check)
                            .with_size(metrics::ICON_SM)
                            .text_color(if disabled {
                                tokens.text_muted
                            } else {
                                tokens.accent_text
                            }),
                    )
                })
                .when(!selected, |this| {
                    this.when_some(glyph, |this, glyph| {
                        this.child(
                            Icon::new(glyph)
                                .with_size(metrics::ICON_SM)
                                .text_color(tokens.text_muted),
                        )
                    })
                })
                .child(label),
        )
}

#[allow(clippy::too_many_arguments)]
fn settings_accent_swatch(
    id: &'static str,
    accessibility_label: String,
    selected: bool,
    disabled: bool,
    fill: Hsla,
    foreground: Hsla,
    glyph: Option<IconName>,
    tokens: &theme::Tokens,
    on_change: impl Fn(bool, &ClickEvent, &mut Window, &mut App) + 'static,
) -> BaseRadio {
    BaseRadio::new(id)
        .checked(selected)
        .disabled(disabled)
        .accessibility_label(accessibility_label)
        .on_change(on_change)
        .size(metrics::SETTINGS_SWATCH)
        .rounded(metrics::RADIUS_PILL)
        .border_2()
        .border_color(if selected {
            tokens.accent
        } else {
            tokens.clear
        })
        .focus_visible(|style| style.border_color(tokens.focus))
        .flex()
        .items_center()
        .justify_center()
        .when(!disabled, |this| {
            this.cursor_pointer().hover(|style| style.bg(tokens.hover))
        })
        .child(
            div()
                .size(metrics::SETTINGS_SWATCH_DOT)
                .rounded(metrics::RADIUS_PILL)
                .bg(fill)
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |this| {
                    this.child(
                        Icon::new(IconName::Check)
                            .with_size(metrics::ICON_SM)
                            .text_color(foreground),
                    )
                })
                .when(!selected, |this| {
                    this.when_some(glyph, |this, glyph| {
                        this.child(
                            Icon::new(glyph)
                                .with_size(metrics::ICON_SM)
                                .text_color(foreground),
                        )
                    })
                }),
        )
}

fn settings_choice_chip(
    id: &'static str,
    label: String,
    accessibility_label: String,
    selected: bool,
    disabled: bool,
    tokens: &theme::Tokens,
    on_change: impl Fn(bool, &ClickEvent, &mut Window, &mut App) + 'static,
) -> BaseRadio {
    BaseRadio::new(id)
        .checked(selected)
        .disabled(disabled)
        .accessibility_label(accessibility_label)
        .on_change(on_change)
        .h(metrics::SETTINGS_CHOICE_HEIGHT)
        .flex()
        .items_center()
        .gap(metrics::SPACE_2)
        .px(metrics::SPACE_3)
        .rounded(metrics::RADIUS_PILL)
        .border_2()
        .border_color(tokens.clear)
        .focus_visible(|style| style.border_color(tokens.focus))
        .text_size(metrics::FONT_SM)
        .when(selected, |this| {
            this.bg(tokens.accent_subtle)
                .text_color(tokens.accent_text)
                .font_semibold()
        })
        .when(!selected, |this| {
            this.text_color(if disabled {
                tokens.text_muted
            } else {
                tokens.text
            })
        })
        .when(!disabled, |this| {
            this.cursor_pointer().hover(|style| style.bg(tokens.hover))
        })
        .child(
            div()
                .w(metrics::ICON_SM)
                .flex_shrink_0()
                .when(selected, |this| {
                    this.child(
                        Icon::new(IconName::Check)
                            .with_size(metrics::ICON_SM)
                            .text_color(if disabled {
                                tokens.text_muted
                            } else {
                                tokens.accent_text
                            }),
                    )
                }),
        )
        .child(label)
}

fn settings_color_field(
    label: String,
    state: &Entity<ColorPickerState>,
    accessibility_label: String,
    tokens: &theme::Tokens,
) -> impl IntoElement {
    v_flex()
        .w_full()
        .max_w(px(280.))
        .gap(metrics::SPACE_1)
        .child(
            div()
                .text_size(metrics::FONT_XS)
                .font_medium()
                .text_color(tokens.text_muted)
                .child(label),
        )
        .child(
            ColorSelect::new(state)
                .small()
                .w_full()
                .accessibility_label(accessibility_label),
        )
}

fn settings_group(
    title: String,
    hint: String,
    content: AnyElement,
    tokens: &theme::Tokens,
) -> AnyElement {
    v_flex()
        .w_full()
        .gap(metrics::SPACE_2)
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap(metrics::SPACE_2)
                .px(metrics::SPACE_1)
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .font_semibold()
                        .text_color(tokens.text_muted)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(hint),
                ),
        )
        .child(
            v_flex()
                .w_full()
                .rounded(metrics::RADIUS_LG)
                .border_1()
                .border_color(tokens.border)
                .bg(tokens.raised)
                .p(metrics::SPACE_4)
                .child(content),
        )
        .into_any_element()
}

fn settings_option_block(
    id: &'static str,
    title: String,
    hint: String,
    current: String,
    controls: AnyElement,
    tokens: &theme::Tokens,
) -> impl IntoElement {
    v_flex()
        .w_full()
        .gap(metrics::SPACE_1)
        .child(
            h_flex()
                .w_full()
                .items_start()
                .gap(metrics::SPACE_4)
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(metrics::FONT_SM)
                        .font_medium()
                        .text_color(tokens.text)
                        .child(title),
                )
                .child(
                    div()
                        .id(id)
                        .test_support()
                        .aria_label(current.clone())
                        .flex_1()
                        .min_w_0()
                        .text_right()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(current),
                ),
        )
        .child(
            div()
                .text_size(metrics::FONT_XS)
                .text_color(tokens.text_muted)
                .child(hint),
        )
        .child(div().w_full().pt(metrics::SPACE_1).child(controls))
}

fn settings_separator(tokens: &theme::Tokens) -> impl IntoElement {
    div()
        .w_full()
        .h(metrics::DIVIDER)
        .flex_shrink_0()
        .bg(tokens.border)
}

fn detail_field(
    label: String,
    value: impl IntoElement,
    tokens: &theme::Tokens,
) -> impl IntoElement {
    v_flex()
        .w_full()
        .gap(px(2.))
        .child(
            div()
                .text_size(metrics::FONT_XS)
                .text_color(tokens.text_muted)
                .child(label),
        )
        .child(
            div()
                .w_full()
                .text_size(metrics::FONT_MD)
                .text_color(tokens.text)
                .child(value),
        )
}

fn detail_fact(label: String, value: String, tokens: &theme::Tokens) -> impl IntoElement {
    h_flex()
        .w_full()
        .items_center()
        .gap(metrics::SPACE_3)
        .child(
            div()
                .w(px(76.))
                .flex_shrink_0()
                .text_size(metrics::FONT_XS)
                .text_color(tokens.text_muted)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(metrics::FONT_MD)
                .text_color(tokens.text)
                .child(value),
        )
}

fn detail_code_field(
    label: String,
    copy_id: &'static str,
    value: Option<String>,
    fallback: String,
    strings: &'static Strings,
    tokens: &theme::Tokens,
    mono_font: &SharedString,
) -> AnyElement {
    let Some(value) = value else {
        return detail_field(
            label,
            div()
                .text_size(metrics::FONT_MD)
                .text_color(tokens.text_muted)
                .child(fallback)
                .into_any_element(),
            tokens,
        )
        .into_any_element();
    };
    let copy_label = Strings::fill(&strings.copy_field, &[("field", label.as_str())]);
    v_flex()
        .w_full()
        .gap(px(2.))
        .child(
            div()
                .text_size(metrics::FONT_XS)
                .text_color(tokens.text_muted)
                .child(label),
        )
        .child(
            h_flex()
                .w_full()
                .items_start()
                .gap(metrics::SPACE_1)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .rounded(metrics::RADIUS_SM)
                        .bg(tokens.muted)
                        .px(metrics::SPACE_2)
                        .py(metrics::SPACE_1)
                        .font_family(mono_font.clone())
                        .text_size(metrics::FONT_SM)
                        .text_color(tokens.text)
                        .child(value.clone()),
                )
                .child(
                    Clipboard::new(copy_id)
                        .value(value)
                        .tooltip(strings.copy_value.clone())
                        .accessibility_label(copy_label),
                ),
        )
        .into_any_element()
}

mod table;
pub(crate) use table::AppTable;
pub use table::bind_keys;
use table::{COLUMN_LIMITS, COLUMNS, texture_from_icon};

#[cfg(test)]
mod headless_tests;
#[cfg(test)]
mod tests;
