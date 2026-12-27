//! Installed-application list, search, sorting, and details view.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::base::{Radio as BaseRadio, Tab, Tabs};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, FocusTrapElement as _, Icon, SelectionKey, Sizable as _,
    TITLE_BAR_HEIGHT, TitleBar,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    clipboard::Clipboard,
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    status_bar::StatusBar,
    table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use unis_app::{
    AppIcon, CleanupCancellation, CleanupMode, CleanupOutcome, CleanupPhase, CleanupProgress,
    HistoryRefresh, LeftoverPreviewSession, LeftoverScanPhase, LeftoverScanProgress,
    LeftoverSnapshotSession, RestorePlan, RestoreReport, WindowPickerCopy,
    describe_uninstall_command,
};
use unis_core::{
    AccentPreference, AccentPreset, AppCategory, AppFilter, AppLanguage, AppSortKey, AppSource,
    AppearanceSettings, BackupSummary, BasePalettePreference, ColumnWidths, EffectiveMotion,
    EffectiveWindowMaterial, ExitOutcome, HistoryEntry, HistoryKind, INSTALL_DATE_COLUMN_MAX_WIDTH,
    INSTALL_DATE_COLUMN_MIN_WIDTH, InstallScope, InstalledApp, IrreversibleChange, JobState,
    LeftoverTarget, MaterialUnavailableReason, MotionPreference, NAME_COLUMN_MAX_WIDTH,
    NAME_COLUMN_MIN_WIDTH, OperationHistory, OwnerObservation, OwnerWindow, OwnershipLookup,
    PUBLISHER_COLUMN_MAX_WIDTH, PUBLISHER_COLUMN_MIN_WIDTH, Palette, RemovalState,
    ResolvedAppearance, SIZE_COLUMN_MAX_WIDTH, SIZE_COLUMN_MIN_WIDTH, SortDirection, SortSpec,
    SystemAppearance, ThemePreference, UiSettings, UninstallMode, UninstallPlan, UninstallReceipt,
    UninstallResult, VERSION_COLUMN_MAX_WIDTH, VERSION_COLUMN_MIN_WIDTH, VisibleColumns,
    WindowMaterialPreference, mica_unavailable_reason, query_app_indices,
    registry_key_display_path,
};

use crate::actions::{AppActions, ScanActionError, SystemActions, UninstallProgress};
use crate::components::{
    ActionTone, action_button, app_icon, disclosure_toggle, fact_line, flag_badge, loading_spinner,
    loading_state_view, notice_panel, notice_presentation, pane_heading, pill, progress_meter,
    state_icon, state_view,
};
use crate::context_menu::AppContextMenu;
use crate::format::{
    format_install_date, format_local_timestamp, format_size_bytes, format_size_kb,
};
use crate::i18n::{Locale, Strings};
use crate::leftover::{LeftoverPreviewView, target_label};
use crate::row_motion::{self, RowFrame};
use crate::scroll_motion::SmoothScroll;
use crate::settings_page::SettingsCategory;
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
    pub(crate) about_whats_new_open: bool,
    pub(crate) about_licenses_open: bool,
    pub(crate) diagnostic_preview: Option<unis_app::DiagnosticReport>,
    pub(crate) checking_updates: bool,
    pub(crate) update_status: Option<Result<unis_core::UpdateCheckResult, String>>,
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
    page: InventoryPage,
    page_selection: HashMap<InventoryPage, String>,
    page_motion: Option<PageMotion>,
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
enum InventoryPage {
    #[default]
    Software,
    StoreApps,
    SystemComponents,
    Updates,
    History,
    Settings,
}

impl InventoryPage {
    const ALL: [Self; 6] = [
        Self::Software,
        Self::StoreApps,
        Self::SystemComponents,
        Self::Updates,
        Self::History,
        Self::Settings,
    ];

    fn category(self) -> Option<AppCategory> {
        match self {
            Self::Software => Some(AppCategory::Software),
            Self::StoreApps => Some(AppCategory::StoreApps),
            Self::SystemComponents => Some(AppCategory::SystemComponents),
            Self::Updates => Some(AppCategory::Updates),
            Self::History | Self::Settings => None,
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
    ScanInput {
        input: Entity<InputState>,
        error: Option<String>,
        notice: Option<String>,
    },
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
        Modal::ScanInput { .. } => "scan-input",
        Modal::OwnershipLookup { .. } => "ownership-lookup",
        Modal::OwnershipResult { .. } => "ownership-result",
        Modal::UninstallConfirm { .. } => "uninstall-confirm",
        Modal::Busy { .. } => "busy",
        Modal::Notice { .. } => "notice",
        Modal::Leftovers { .. } => "leftovers",
        Modal::CleanupConfirm { .. } => "cleanup-confirm",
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
                    this.selected_id = table
                        .read(cx)
                        .delegate()
                        .app_id_at(*row)
                        .map(str::to_string);
                    this.sync_delegate_selection(cx);
                    cx.notify();
                }
                TableEvent::ClearSelection => {
                    this.selected_id = None;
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
            about_whats_new_open: false,
            about_licenses_open: false,
            diagnostic_preview: None,
            checking_updates: false,
            update_status: None,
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
        self.selected_id = {
            let table = self.table.read(cx);
            table
                .selected_row()
                .and_then(|row| table.delegate().app_id_at(row))
                .map(str::to_string)
        };
        self.sync_delegate_selection(cx);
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
        if let Some(Modal::ScanInput { input, .. }) = &self.modal {
            let placeholder = locale.strings().scan_target_placeholder.clone();
            input.update(cx, |input, cx| {
                input.set_placeholder(placeholder, window, cx);
            });
        }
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

    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |input, cx| {
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn select_page(&mut self, page: InventoryPage, window: &mut Window, cx: &mut Context<Self>) {
        self.user_navigated = true;
        if self.page == page {
            return;
        }
        let content_focused = self.search.read(cx).focus_handle(cx).is_focused(window)
            || self.table.read(cx).focus_handle(cx).is_focused(window);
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
        self.page_motion = (!spec.page_fade.is_zero()).then_some(PageMotion {
            started_at: now,
            direction,
        });
        if let Some(category) = page.category() {
            self.filter.category = category;
            self.selected_id = preferred;
            self.rebuild_rows(cx);
        }
        // The search field and table unmount on the settings page; hand focus
        // to the page root so shortcuts keep working without stealing focus
        // from the tab that was just clicked.
        if matches!(page, InventoryPage::Settings | InventoryPage::History) && content_focused {
            self.page_focus.focus(window, cx);
        }
        cx.notify();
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
    }

    fn open_scan_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.active().is_some() {
            return;
        }
        let strings = self.locale.strings();
        let placeholder = strings.scan_target_placeholder.clone();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this: &mut Self, _input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit_scan_dialog(window, cx);
                }
            },
        );
        self._subscriptions.push(subscription);
        self.modal = Some(Modal::ScanInput {
            input: input.clone(),
            error: None,
            notice: None,
        });
        self.modal_focus.focus(window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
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

    fn submit_scan_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = {
            let Some(Modal::ScanInput {
                input,
                error,
                notice,
            }) = &mut self.modal
            else {
                return;
            };
            let target = input.read(cx).value().trim().to_string();
            if target.is_empty() {
                *error = Some(self.locale.strings().scan_empty_error.clone());
                *notice = None;
                cx.notify();
                return;
            }
            target
        };
        self.start_target_scan(target, window, cx);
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
                self.surface_or_store_scan_result(app_name, session, false, rescan, cx);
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

    fn submit_global_scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.modal, Some(Modal::ScanInput { .. })) {
            return;
        }
        if let Some(session) = self.leftover_cache.global.clone() {
            let scope = self.locale.strings().scan_global_scope.clone();
            self.show_leftover_preview(
                scope,
                session,
                false,
                LeftoverRescan::Global,
                ReviewFreshness::CachedOrStale,
                cx,
            );
            self.modal_focus.focus(window, cx);
            cx.notify();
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
                self.surface_or_store_scan_result(
                    scope,
                    session,
                    false,
                    LeftoverRescan::Global,
                    cx,
                );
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
        if !matches!(task.stage(), TaskStage::Scan(_)) {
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
                let view =
                    cx.new(|_| LeftoverPreviewView::from_session(session, locale).embedded());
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
        self.search.update(cx, |input, cx| {
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn dismiss_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
            return;
        }
        let Some(modal) = self.modal.take() else {
            if self.tasks.outcome().is_some() && self.tasks.dismiss_outcome() {
                self.search.update(cx, |input, cx| {
                    input.focus(window, cx);
                });
                cx.notify();
                return;
            }
            if self.tasks.hide() {
                self.search.update(cx, |input, cx| {
                    input.focus(window, cx);
                });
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
            } => Some(Modal::Leftovers {
                view,
                app_name,
                reboot_required,
                rescan,
                freshness,
                cleanup: CleanupState::Idle,
            }),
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
            self.search.update(cx, |input, cx| {
                input.focus(window, cx);
            });
        }
        cx.notify();
    }

    fn uninstall_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some()
            || self.tasks.active().is_some()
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
                self.surface_or_store_scan_result(app_name, session, reboot_required, rescan, cx);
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
                    self.tasks.show_outcome(TaskOutcome::new(
                        NoticeTone::Info,
                        strings.leftover_cleanup_nothing_title.clone(),
                        strings.leftover_cleanup_nothing_body.clone(),
                    ));
                } else if surface {
                    if selected_count == 0 {
                        self.modal = Some(Modal::Leftovers {
                            view: previous,
                            app_name,
                            reboot_required,
                            rescan,
                            freshness: next_freshness,
                            cleanup: CleanupState::Idle,
                        });
                    } else {
                        let mode = self.default_cleanup_mode();
                        self.modal = Some(Modal::CleanupConfirm {
                            view: previous,
                            app_name,
                            reboot_required,
                            rescan,
                            freshness: next_freshness,
                            mode,
                        });
                    }
                } else {
                    self.detach_review(
                        previous,
                        app_name,
                        reboot_required,
                        rescan,
                        next_freshness,
                        CleanupState::Idle,
                        cx,
                    );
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
                if surface {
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
                if surface {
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
        self.modal = Some(Modal::Leftovers {
            view,
            app_name,
            reboot_required,
            rescan,
            freshness,
            cleanup: CleanupState::Idle,
        });
        cx.notify();
    }

    fn set_cleanup_mode(&mut self, backup: bool, cx: &mut Context<Self>) {
        if let Some(Modal::CleanupConfirm { mode, .. }) = &mut self.modal {
            *mode = if backup {
                CleanupMode::Backup
            } else {
                CleanupMode::Permanent
            };
            cx.notify();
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
                                view.finish_cleanup(
                                    leftovers,
                                    app_name,
                                    reboot_required,
                                    rescan,
                                    result,
                                    cx,
                                );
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
            }) => {
                self.clear_leftover_cache();
                self.detached_review = None;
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
                let template = if skipped_targets == 0 {
                    &strings.leftover_cleanup_done_body
                } else {
                    values.push(("skipped", skipped.as_str()));
                    &strings.leftover_cleanup_done_body_skipped
                };
                let body = Strings::fill(template, &values);
                if let Some(receipt) = &mut receipt {
                    receipt.record_backup_cleanup(
                        manifest.id.clone(),
                        manifest.entries.len(),
                        skipped_targets,
                    );
                    self.uninstall_receipt = Some(receipt.clone());
                }
                let mut outcome = TaskOutcome::new(
                    NoticeTone::Success,
                    strings.leftover_cleanup_done_title.clone(),
                    body,
                )
                .with_backups();
                if let Some(receipt) = receipt {
                    outcome = outcome.with_receipt(receipt);
                }
                self.tasks.show_outcome(outcome);
            }
            Ok(CleanupOutcome::Deleted {
                deleted_targets,
                skipped_targets,
            }) => {
                self.clear_leftover_cache();
                self.detached_review = None;
                self.reload(cx);
                let count = deleted_targets.to_string();
                let skipped = skipped_targets.to_string();
                let mut values = vec![("count", count.as_str())];
                let template = if skipped_targets == 0 {
                    &strings.leftover_permanent_cleanup_done_body
                } else {
                    values.push(("skipped", skipped.as_str()));
                    &strings.leftover_permanent_cleanup_done_body_skipped
                };
                let body = Strings::fill(template, &values);
                if let Some(receipt) = &mut receipt {
                    receipt.record_permanent_cleanup(deleted_targets, skipped_targets);
                    self.uninstall_receipt = Some(receipt.clone());
                }
                let mut outcome = TaskOutcome::new(
                    NoticeTone::Success,
                    strings.leftover_permanent_cleanup_done_title.clone(),
                    body,
                );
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
                self.detach_review(
                    leftovers,
                    app_name,
                    reboot_required,
                    rescan,
                    ReviewFreshness::CachedOrStale,
                    cleanup,
                    cx,
                );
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
                let body = Strings::fill(&strings.leftover_cleanup_error, &[("detail", &error)]);
                self.detach_review(
                    leftovers,
                    app_name,
                    reboot_required,
                    rescan,
                    ReviewFreshness::CachedOrStale,
                    CleanupState::Failed(error),
                    cx,
                );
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
                    .child(
                        Input::new(&self.search)
                            .small()
                            .cleanable(true)
                            .aria_label(strings.search_label.clone())
                            .prefix(
                                Icon::new(IconName::Search)
                                    .with_size(metrics::ICON_SM)
                                    .text_color(tokens.text_muted),
                            ),
                    ),
            )
            .child(div().flex_1())
            .child(
                Button::new("scan-uninstalled")
                    .secondary()
                    .small()
                    .icon(IconName::Sparkles)
                    .label(strings.scan_uninstalled.clone())
                    .tooltip(strings.scan_uninstalled_tooltip.clone())
                    .accessibility_label(strings.scan_uninstalled_tooltip.clone())
                    .disabled(self.tasks.active().is_some())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_scan_dialog(window, cx);
                    })),
            )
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
            .on_action(cx.listener(|this, _: &ShowSettings, window, cx| {
                if this.modal.is_none() {
                    this.select_page(InventoryPage::Settings, window, cx);
                }
            }))
            .size_full()
            .bg(theme::root_background(&self.resolved_appearance, &tokens))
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
            InventoryPage::Settings => self.render_settings_page(strings, cx),
            InventoryPage::History => self.render_history_page(strings, cx),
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

        h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(self.render_list_area(strings, window, cx))
            .when(self.settings.details_pane_visible, |this| {
                this.child(self.render_details(strings, cx))
            })
            .into_any_element()
    }

    fn default_cleanup_mode(&self) -> CleanupMode {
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
            .bg(tokens.surface)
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
        let searching = !self.filter.query.trim().is_empty()
            || self.filter.quick != unis_core::QuickFilter::All;
        let state = state_view(
            IconName::Search,
            tokens.text_muted,
            &tokens,
            if searching {
                strings.no_results_title.clone()
            } else {
                strings.empty_category_title.clone()
            },
            if searching {
                strings.no_results_body.clone()
            } else {
                strings.empty_category_body.clone()
            },
        );
        state.when(searching, |this| {
            this.child(
                action_button(
                    "clear-filters",
                    strings.clear_filters.clone(),
                    ActionTone::Secondary,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.clear_filters(window, cx);
                })),
            )
        })
    }

    fn render_details(&mut self, strings: &'static Strings, cx: &mut Context<Self>) -> AnyElement {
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
            .w(px(f32::from(self.settings.details_pane_width)))
            .flex_shrink_0()
            .h_full()
            .border_l_1()
            .border_color(tokens.border)
            .bg(tokens.surface)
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
            .child(
                v_flex()
                    .id("app-details-scroll-area")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scrollbar()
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
            Modal::ScanInput {
                input,
                error,
                notice,
            } => (
                px(500.),
                self.render_scan_modal(
                    input,
                    error.as_deref(),
                    notice.as_deref(),
                    strings,
                    &tokens,
                    cx,
                ),
            ),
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
            Modal::Shortcuts => (px(440.), self.render_shortcuts_modal(strings, &tokens, cx)),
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
        let header = h_flex()
            .flex_shrink_0()
            .w_full()
            .justify_center()
            .border_b_1()
            .border_color(tokens.border)
            .bg(tokens.surface)
            .child(
                v_flex()
                    .w_full()
                    .max_w(metrics::SETTINGS_CONTENT_WIDTH)
                    .gap(metrics::SPACE_1)
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_4)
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
                    ),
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
                    .max_w(metrics::SETTINGS_CONTENT_WIDTH)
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
            .bg(tokens.surface);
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
            list = list.child(
                h_flex()
                    .id("history-error-banner")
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
                            .child(error.clone()),
                    ),
            );
        }
        if let Some(error) = &self.history.save_error {
            list = list.child(
                h_flex()
                    .id("history-save-error")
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
                                &strings.history_save_error,
                                &[("detail", error)],
                            )),
                    ),
            );
        }
        let pending = self.history.history.pending_rechecks().len();
        if pending > 0 {
            list = list.child(
                h_flex()
                    .id("history-reboot-hint")
                    .test_support()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.warning)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::Clock)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::FONT_SM)
                            .child(Strings::fill(
                                &strings.history_reboot_pending,
                                &[("count", &pending.to_string())],
                            )),
                    ),
            );
        }
        for (index, entry) in self.history.history.entries.iter().enumerate() {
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
                .gap(metrics::SPACE_1)
                .rounded(metrics::RADIUS_MD)
                .border_1()
                .border_color(tokens.border)
                .bg(tokens.raised)
                .px(metrics::SPACE_3)
                .py(metrics::SPACE_3)
                .child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap(metrics::SPACE_3)
                        .child(
                            Icon::new(icon)
                                .with_size(metrics::ICON_MD)
                                .text_color(tokens.accent),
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
                        .pl(px(28.))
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
                        .pl(px(28.))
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
                    .child(list),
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
            let preview = settings_base_preview(palette, seed, metrics::SETTINGS_BASE_TILE_WIDTH)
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
        let controls = v_flex()
            .w_full()
            .gap(metrics::SPACE_3)
            .child(tiles)
            .when(custom_selected && !high_contrast, |this| {
                this.child(
                    ColorPicker::new(&self.base_picker)
                        .small()
                        .label(strings.base_palette_custom.clone())
                        .accessibility_label(strings.base_palette_custom.clone()),
                )
            })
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
                this.child(
                    ColorPicker::new(&self.accent_picker)
                        .small()
                        .label(strings.accent_custom.clone())
                        .accessibility_label(strings.accent_custom.clone()),
                )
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
        let material_reason = mica_unavailable_reason(&self.system_appearance);
        let material_reason_text = material_reason
            .map(|reason| material_reason_label(reason, strings))
            .unwrap_or_default();
        let mica_disabled = high_contrast || material_reason.is_some();
        let mica_reason_for_reader = if high_contrast {
            high_contrast_reason
        } else {
            material_reason.map(|_| material_reason_text.as_str())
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
                "settings-material-mica",
                strings.material_mica.clone(),
                option_accessibility_label(&strings.material_mica, mica_reason_for_reader),
                appearance.material == WindowMaterialPreference::Mica,
                mica_disabled,
                tokens,
                settings_choice_handler(cx, |this, window, cx| {
                    this.set_material_preference(WindowMaterialPreference::Mica, window, cx);
                }),
            ))
            .into_any_element();
        let mut material_current = if resolved.material == EffectiveWindowMaterial::Mica {
            strings.material_current_mica.clone()
        } else {
            strings.material_current_solid.clone()
        };
        if resolved.material_fallback.is_some()
            && let Some(reason) = material_reason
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
        if let Some(reason) = mica_reason_for_reader {
            block = block.child(
                div()
                    .id("settings-material-unavailable")
                    .test_support()
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
                    .child(reason.to_string()),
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
    fn render_scan_modal(
        &self,
        input: &Entity<InputState>,
        error: Option<&str>,
        notice: Option<&str>,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let global_cached = self.leftover_cache.global.is_some();
        let mut body = v_flex().w_full().gap(metrics::SPACE_4).child(
            div()
                .text_size(metrics::FONT_SM)
                .text_color(tokens.text_muted)
                .child(strings.scan_dialog_body.clone()),
        );
        if let Some(notice) = notice {
            body = body.child(
                h_flex()
                    .id("scan-dialog-notice")
                    .test_support()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.border)
                    .bg(tokens.muted)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::Info)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::FONT_SM)
                            .text_color(tokens.text)
                            .child(notice.to_string()),
                    ),
            );
        }
        body = body.child(
            v_flex()
                .id("scan-global-section")
                .test_support()
                .w_full()
                .gap(metrics::SPACE_2)
                .rounded(metrics::RADIUS_MD)
                .border_1()
                .border_color(if global_cached {
                    tokens.border
                } else {
                    tokens.accent
                })
                .bg(tokens.muted)
                .px(metrics::SPACE_3)
                .py(metrics::SPACE_3)
                .child(
                    div()
                        .text_size(metrics::FONT_MD)
                        .font_semibold()
                        .child(strings.scan_global_title.clone()),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_SM)
                        .text_color(tokens.text_muted)
                        .child(if global_cached {
                            strings.scan_global_cached_hint.clone()
                        } else {
                            strings.scan_global_hint.clone()
                        }),
                )
                .child(
                    h_flex().child(
                        Button::new("scan-global")
                            .primary()
                            .small()
                            .icon(IconName::Monitor)
                            .label(if global_cached {
                                strings.scan_global_view_cached.clone()
                            } else {
                                strings.scan_global_action.clone()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_global_scan(window, cx)
                            })),
                    ),
                ),
        );
        body = body.child(
            v_flex()
                .id("scan-exact-section")
                .test_support()
                .w_full()
                .gap(metrics::SPACE_2)
                .pt(metrics::SPACE_1)
                .child(
                    div()
                        .text_size(metrics::FONT_SM)
                        .font_semibold()
                        .text_color(tokens.text_muted)
                        .child(strings.scan_exact_title.clone()),
                )
                .child(
                    v_flex()
                        .w_full()
                        .gap(metrics::SPACE_1)
                        .child(
                            div()
                                .text_size(metrics::FONT_XS)
                                .text_color(tokens.text_muted)
                                .child(strings.scan_target_label.clone()),
                        )
                        .child(div().id("scan-target-input").test_support().w_full().child(
                            Input::new(input).aria_label(strings.scan_target_label.clone()),
                        )),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(strings.scan_exact_match_hint.clone()),
                ),
        );
        if let Some(error) = error {
            body = body.child(
                h_flex()
                    .id("scan-dialog-error")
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
        let footer = h_flex()
            .gap(metrics::SPACE_2)
            .child(
                Button::new("scan-dialog-cancel")
                    .secondary()
                    .small()
                    .label(strings.uninstall_cancel.clone())
                    .on_click(cx.listener(|this, _, window, cx| this.close_modal(window, cx))),
            )
            .child(
                Button::new("scan-dialog-start")
                    .primary()
                    .small()
                    .icon(IconName::Search)
                    .label(strings.scan_start.clone())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.submit_scan_dialog(window, cx)),
                    ),
            )
            .into_any_element();
        modal_frame(
            strings.scan_dialog_title.clone(),
            IconName::Sparkles,
            tokens.accent,
            tokens,
            true,
            strings.close.clone(),
            self.scroll_body(body.into_any_element(), tokens),
            footer,
            cx,
        )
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
        let mut alerts = Vec::new();
        if matches!(rescan, LeftoverRescan::Global) {
            alerts.push(
                h_flex()
                    .id("leftover-global-notice")
                    .test_support()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.border)
                    .bg(tokens.muted)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::Info)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::FONT_SM)
                            .text_color(tokens.text_muted)
                            .child(strings.leftover_global_notice.clone()),
                    )
                    .into_any_element(),
            );
        } else if matches!(rescan, LeftoverRescan::AfterUninstall { .. }) {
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
                            .child(Strings::fill(
                                &strings.leftover_cleanup_error,
                                &[("detail", error)],
                            )),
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
            IconName::Sparkles,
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
            self.search.update(cx, |input, cx| {
                input.focus(window, cx);
            });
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
            self.search.update(cx, |input, cx| {
                input.focus(window, cx);
            });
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
                Icon::new(IconName::Sparkles)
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
                    .icon(IconName::Sparkles)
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
        }) => Some(HistoryKind::Cleanup {
            app_name,
            backup_id: Some(manifest.id.clone()),
            quarantined_targets: manifest.entries.len(),
            permanently_deleted_targets: 0,
            skipped_targets: *skipped_targets,
            cancelled: false,
            rolled_back: false,
        }),
        Ok(CleanupOutcome::Deleted {
            deleted_targets,
            skipped_targets,
        }) => Some(HistoryKind::Cleanup {
            app_name,
            backup_id: None,
            quarantined_targets: 0,
            permanently_deleted_targets: *deleted_targets,
            skipped_targets: *skipped_targets,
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
                title: backup_id.clone(),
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
        TaskStage::Scan(_) => {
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

fn settings_base_preview(palette: Palette, seed: Hsla, width: Pixels) -> impl IntoElement {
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

const COLUMNS: [AppSortKey; 5] = [
    AppSortKey::Name,
    AppSortKey::Publisher,
    AppSortKey::Version,
    AppSortKey::Size,
    AppSortKey::InstallDate,
];

const COLUMN_LIMITS: [(u16, u16); 5] = [
    (NAME_COLUMN_MIN_WIDTH, NAME_COLUMN_MAX_WIDTH),
    (PUBLISHER_COLUMN_MIN_WIDTH, PUBLISHER_COLUMN_MAX_WIDTH),
    (VERSION_COLUMN_MIN_WIDTH, VERSION_COLUMN_MAX_WIDTH),
    (SIZE_COLUMN_MIN_WIDTH, SIZE_COLUMN_MAX_WIDTH),
    (INSTALL_DATE_COLUMN_MIN_WIDTH, INSTALL_DATE_COLUMN_MAX_WIDTH),
];

fn texture_from_icon(icon: &AppIcon) -> Option<Arc<RenderImage>> {
    let expected = (icon.width as usize)
        .checked_mul(icon.height as usize)?
        .checked_mul(4)?;
    if icon.width == 0
        || icon.height == 0
        || icon.width > 1024
        || icon.height > 1024
        || icon.rgba.len() != expected
    {
        return None;
    }
    let mut bgra = icon.rgba.clone();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(icon.width, icon.height, bgra)?;
    let frame = image::Frame::new(buffer);
    Some(Arc::new(RenderImage::new(vec![frame])))
}

/// Table delegate over an immutable snapshot, keeping only visible indices.
pub(crate) struct AppTable {
    locale: Locale,
    column_widths: ColumnWidths,
    visible_columns: VisibleColumns,
    available_width: Option<Pixels>,
    snapshot: Arc<[InstalledApp]>,
    icons: Arc<BTreeMap<String, Arc<RenderImage>>>,
    pub(crate) rows: Vec<usize>,
    filter: AppFilter,
    sort: SortSpec,
    sort_explicit: bool,
    row_entries: HashMap<String, Instant>,
    pending_row_entries: HashMap<String, Instant>,
    last_visible_ids: Vec<String>,
    current_visible_ids: Vec<String>,
    selected_id: Option<String>,
    pub(crate) pending_context_menu: Option<(InstalledApp, Point<Pixels>)>,
}

impl AppTable {
    fn new(locale: Locale) -> Self {
        Self {
            locale,
            column_widths: ColumnWidths::default(),
            visible_columns: VisibleColumns::default(),
            available_width: None,
            snapshot: Arc::from(Vec::new().into_boxed_slice()),
            icons: Arc::new(BTreeMap::new()),
            rows: Vec::new(),
            filter: AppFilter::new(),
            sort: SortSpec::default(),
            sort_explicit: false,
            row_entries: HashMap::new(),
            pending_row_entries: HashMap::new(),
            last_visible_ids: Vec::new(),
            current_visible_ids: Vec::new(),
            selected_id: None,
            pending_context_menu: None,
        }
    }

    fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
    }

    fn set_column_widths(&mut self, widths: ColumnWidths) {
        self.column_widths = widths.clamped();
    }

    fn set_visible_columns(&mut self, visible: VisibleColumns) {
        self.visible_columns = visible;
    }

    fn active_column_indices(&self) -> Vec<usize> {
        let mut cols = Vec::with_capacity(COLUMNS.len());
        cols.push(0);
        if self.visible_columns.publisher {
            cols.push(1);
        }
        if self.visible_columns.version {
            cols.push(2);
        }
        if self.visible_columns.size {
            cols.push(3);
        }
        if self.visible_columns.install_date {
            cols.push(4);
        }
        cols
    }

    fn logical_column(&self, display_col: usize) -> usize {
        self.active_column_indices()
            .get(display_col)
            .copied()
            .unwrap_or(0)
    }

    fn set_available_width(&mut self, width: Option<Pixels>) -> bool {
        if self.available_width == width {
            return false;
        }
        let before = self.display_column_widths();
        self.available_width = width;
        self.display_column_widths() != before
    }

    fn display_column_widths(&self) -> ColumnWidths {
        let preferred = self.column_widths.clamped();
        match self.available_width {
            Some(available) => fit_column_widths(preferred, f32::from(available)),
            None => preferred,
        }
    }

    /// Turns the widths reported after a resize into saved preferences.
    ///
    /// The table component reports a live resize by changing only the column
    /// on the left of the divider. The divider is treated as a splitter: its
    /// movement also trades width with the column on the right, using spare
    /// window space only after that neighbor reaches its minimum width.
    /// Other columns keep their displayed widths, including in a fitted
    /// layout where preferences are scaled back into a visible width budget.
    fn preferred_widths_after_resize(&self, reported: ColumnWidths) -> ColumnWidths {
        let preferred = self.column_widths.clamped();
        let before = self.display_column_widths();
        if reported == before {
            return preferred;
        }
        let before_values = before.to_array();
        let reported_values = reported.to_array();
        let mut changed = None;
        for index in 0..COLUMNS.len() {
            if before_values[index] == reported_values[index] {
                continue;
            }
            if changed.is_some() {
                // A report that moves several columns is not a drag; keep the
                // whole reported layout instead of guessing a divider.
                return reported.clamped();
            }
            changed = Some(index);
        }
        let Some(index) = changed else {
            return preferred;
        };
        let delta = i32::from(reported_values[index]) - i32::from(before_values[index]);
        let after = split_column_resize(before, index, delta, self.available_width);
        if after == before {
            return preferred;
        }
        if before == preferred {
            return after.clamped();
        }
        preferences_for_fitted_display(after, preferred, self.available_width)
    }

    fn set_icons(&mut self, icons: Arc<BTreeMap<String, Arc<RenderImage>>>) {
        self.icons = icons;
    }

    #[cfg(test)]
    fn replace_snapshot(&mut self, snapshot: Arc<[InstalledApp]>, filter: AppFilter) {
        self.replace_snapshot_with_motion(
            snapshot,
            filter,
            theme::motion_spec(EffectiveMotion::Off),
            Instant::now(),
        );
    }

    fn replace_snapshot_with_motion(
        &mut self,
        snapshot: Arc<[InstalledApp]>,
        filter: AppFilter,
        motion: theme::MotionSpec,
        now: Instant,
    ) {
        let old_ids = self
            .rows
            .iter()
            .map(|&index| self.snapshot[index].id.clone())
            .collect::<Vec<_>>();
        self.snapshot = snapshot;
        self.filter = filter;
        self.rebuild_rows_from_ids(old_ids, motion, now);
    }

    #[cfg(test)]
    fn set_filter(&mut self, filter: AppFilter) {
        self.set_filter_with_motion(
            filter,
            theme::motion_spec(EffectiveMotion::Off),
            Instant::now(),
        );
    }

    fn set_filter_with_motion(
        &mut self,
        filter: AppFilter,
        motion: theme::MotionSpec,
        now: Instant,
    ) {
        self.filter = filter;
        self.rebuild_rows(motion, now);
    }

    fn rebuild_rows(&mut self, motion: theme::MotionSpec, now: Instant) {
        let old_ids = self
            .rows
            .iter()
            .map(|&index| self.snapshot[index].id.clone())
            .collect::<Vec<_>>();
        self.rebuild_rows_from_ids(old_ids, motion, now);
    }

    fn rebuild_rows_from_ids(
        &mut self,
        old_ids: Vec<String>,
        motion: theme::MotionSpec,
        now: Instant,
    ) {
        self.rows = query_app_indices(&self.snapshot, &self.filter, self.sort);
        if motion.row_fade.is_zero() {
            self.row_entries.clear();
            self.pending_row_entries.clear();
            return;
        }
        let new_ids = self
            .rows
            .iter()
            .map(|&index| self.snapshot[index].id.clone())
            .collect::<std::collections::HashSet<_>>();
        self.row_entries.retain(|id, started| {
            new_ids.contains(id) && now.saturating_duration_since(*started) < motion.row_fade
        });
        self.pending_row_entries.retain(|id, started| {
            new_ids.contains(id) && now.saturating_duration_since(*started) < motion.row_fade
        });
        let old_ids = old_ids
            .into_iter()
            .collect::<std::collections::HashSet<_>>();
        for &index in &self.rows {
            let id = &self.snapshot[index].id;
            if !old_ids.contains(id) && !self.row_entries.contains_key(id) {
                self.pending_row_entries.entry(id.clone()).or_insert(now);
            }
        }
    }

    fn begin_render_frame(&mut self, motion: theme::MotionSpec, now: Instant) {
        self.last_visible_ids = std::mem::take(&mut self.current_visible_ids);
        self.row_entries.retain(|_, started| {
            !motion.row_fade.is_zero() && now.saturating_duration_since(*started) < motion.row_fade
        });
        self.pending_row_entries.retain(|_, started| {
            !motion.row_fade.is_zero() && now.saturating_duration_since(*started) < motion.row_fade
        });
    }

    fn visible_rows_snapshot(&self) -> Vec<(usize, InstalledApp)> {
        let ids = if self.current_visible_ids.is_empty() {
            &self.last_visible_ids
        } else {
            &self.current_visible_ids
        };
        ids.iter()
            .filter_map(|id| {
                let row = self.row_of_id(id)?;
                Some((row, self.snapshot[self.rows[row]].clone()))
            })
            .collect()
    }

    fn row_frame(&mut self, row: usize, motion: theme::MotionSpec, now: Instant) -> RowFrame {
        let Some(id) = self.app_id_at(row) else {
            return RowFrame {
                opacity: 1.0,
                offset: px(0.),
                active: false,
            };
        };
        let id = id.to_string();
        if !self.current_visible_ids.contains(&id) {
            self.current_visible_ids.push(id.clone());
        }
        let started_at = self.row_entries.get(&id).copied().or_else(|| {
            let started = self.pending_row_entries.remove(&id)?;
            self.row_entries.insert(id.clone(), started);
            Some(started)
        });
        let Some(started_at) = started_at else {
            return RowFrame {
                opacity: 1.0,
                offset: px(0.),
                active: false,
            };
        };
        let frame = row_motion::enter(motion, started_at, now);
        if !frame.active {
            self.row_entries.remove(&id);
        }
        frame
    }

    fn app_at(&self, row: usize) -> Option<&InstalledApp> {
        self.rows
            .get(row)
            .and_then(|&snapshot_index| self.snapshot.get(snapshot_index))
    }

    fn app_id_at(&self, row: usize) -> Option<&str> {
        self.app_at(row).map(|app| app.id.as_str())
    }

    fn row_of_id(&self, id: &str) -> Option<usize> {
        self.rows
            .iter()
            .position(|&snapshot_index| self.snapshot[snapshot_index].id == id)
    }

    fn sort_indicator(&self, key: AppSortKey) -> ColumnSort {
        if self.sort_explicit && self.sort.key == key {
            match self.sort.direction {
                SortDirection::Ascending => ColumnSort::Ascending,
                SortDirection::Descending => ColumnSort::Descending,
            }
        } else {
            ColumnSort::Default
        }
    }

    fn next_sort_direction(&self, key: AppSortKey) -> SortDirection {
        if self.sort_explicit && self.sort.key == key {
            match self.sort.direction {
                SortDirection::Ascending => SortDirection::Descending,
                SortDirection::Descending => SortDirection::Ascending,
            }
        } else {
            SortDirection::Descending
        }
    }

    #[cfg(test)]
    fn set_sort(&mut self, key: AppSortKey, direction: SortDirection) {
        self.set_sort_with_motion(
            key,
            direction,
            theme::motion_spec(EffectiveMotion::Off),
            Instant::now(),
        );
    }

    fn set_sort_with_motion(
        &mut self,
        key: AppSortKey,
        direction: SortDirection,
        motion: theme::MotionSpec,
        now: Instant,
    ) {
        self.sort = SortSpec::new(key, direction);
        self.sort_explicit = true;
        self.rebuild_rows(motion, now);
    }

    #[cfg(test)]
    fn reset_sort(&mut self) {
        self.reset_sort_with_motion(theme::motion_spec(EffectiveMotion::Off), Instant::now());
    }

    fn reset_sort_with_motion(&mut self, motion: theme::MotionSpec, now: Instant) {
        self.sort = SortSpec::default();
        self.sort_explicit = false;
        self.rebuild_rows(motion, now);
    }

    fn column_width(&self, col: usize) -> Pixels {
        let widths = self.display_column_widths();
        px(f32::from(match col {
            0 => widths.name,
            1 => widths.publisher,
            2 => widths.version,
            3 => widths.size,
            _ => widths.install_date,
        }))
    }

    fn cell_text(&self, row: usize, col: usize) -> Option<SharedString> {
        let app = self.app_at(row)?;
        let logical_col = self.logical_column(col);
        Some(installed_app_cell_text(app, logical_col, self.locale.strings()).into())
    }
}

impl TableDelegate for AppTable {
    fn columns_count(&self, _: &App) -> usize {
        self.active_column_indices().len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        let strings = self.locale.strings();
        let logical = self.logical_column(col);
        let key = COLUMNS.get(logical).copied().unwrap_or(AppSortKey::Name);
        let sort = self.sort_indicator(key);
        let paddings = Edges {
            top: px(0.),
            bottom: px(0.),
            left: metrics::TABLE_CELL_PAD_X,
            right: metrics::TABLE_CELL_PAD_X,
        };
        match logical {
            0 => Column::new("name", strings.col_name.clone())
                .width(self.column_width(0))
                .min_width(metrics::COL_NAME_MIN)
                .max_width(metrics::COL_NAME_MAX)
                .paddings(paddings)
                .sort(sort),
            1 => Column::new("publisher", strings.col_publisher.clone())
                .width(self.column_width(1))
                .min_width(metrics::COL_PUBLISHER_MIN)
                .max_width(metrics::COL_PUBLISHER_MAX)
                .paddings(paddings)
                .sort(sort),
            2 => Column::new("version", strings.col_version.clone())
                .width(self.column_width(2))
                .min_width(metrics::COL_VERSION_MIN)
                .max_width(metrics::COL_VERSION_MAX)
                .paddings(paddings)
                .sort(sort),
            3 => Column::new("size", strings.col_size.clone())
                .width(self.column_width(3))
                .min_width(metrics::COL_SIZE_MIN)
                .max_width(metrics::COL_SIZE_MAX)
                .paddings(paddings)
                .sort(sort),
            _ => Column::new("install_date", strings.col_install_date.clone())
                .width(self.column_width(4))
                .min_width(metrics::COL_INSTALL_DATE_MIN)
                .max_width(metrics::COL_INSTALL_DATE_MAX)
                .paddings(paddings)
                .sort(sort),
        }
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let logical = self.logical_column(col_ix);
        let Some(key) = COLUMNS.get(logical).copied() else {
            return;
        };
        let motion = theme::motion_spec(theme::effective_motion(cx));
        let now = cx.background_executor().now();
        match sort {
            ColumnSort::Ascending => {
                self.set_sort_with_motion(key, SortDirection::Ascending, motion, now)
            }
            ColumnSort::Descending => {
                self.set_sort_with_motion(key, SortDirection::Descending, motion, now)
            }
            ColumnSort::Default => self.reset_sort_with_motion(motion, now),
        }
        cx.notify();
    }

    fn row_key(&self, row_ix: usize, _: &App) -> Option<SelectionKey> {
        self.app_id_at(row_ix)
            .map(|id| SelectionKey::from(SharedString::from(id.to_string())))
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        self.cell_text(row, col)
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        let strings = self.locale.strings();
        let logical = self.logical_column(col_ix);
        let key = COLUMNS.get(logical).copied().unwrap_or(AppSortKey::Name);
        let indicator = self.sort_indicator(key);
        let sorted = !matches!(indicator, ColumnSort::Default);
        let icon = match indicator {
            ColumnSort::Ascending => IconName::SortAscending,
            ColumnSort::Descending => IconName::SortDescending,
            ColumnSort::Default => IconName::ChevronsUpDown,
        };
        let label = match logical {
            0 => strings.col_name.clone(),
            1 => strings.col_publisher.clone(),
            2 => strings.col_version.clone(),
            3 => strings.col_size.clone(),
            _ => strings.col_install_date.clone(),
        };
        h_flex()
            .id(("app-sort-header", logical))
            .test_support()
            .w_full()
            .h_full()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap(metrics::SPACE_1)
            .cursor_pointer()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(metrics::FONT_SM)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if sorted {
                        tokens.text
                    } else {
                        tokens.text_muted
                    })
                    .child(label),
            )
            .child(
                Icon::new(icon)
                    .with_size(metrics::ICON_SM)
                    .text_color(if sorted {
                        tokens.accent_text
                    } else {
                        tokens.text_muted
                    }),
            )
            .on_click(cx.listener(move |table, _, _window, cx| {
                cx.stop_propagation();
                let motion = theme::motion_spec(theme::effective_motion(cx));
                let now = cx.background_executor().now();
                let direction = table.delegate().next_sort_direction(key);
                let selected = table.delegate().selected_id.clone();
                table
                    .delegate_mut()
                    .set_sort_with_motion(key, direction, motion, now);
                table.refresh(cx);
                let target = selected
                    .as_deref()
                    .and_then(|id| table.delegate().row_of_id(id))
                    .or_else(|| (table.delegate().rows_count(cx) > 0).then_some(0));
                match target {
                    Some(row) => table.set_selected_row(row, cx),
                    None => table.clear_selection(cx),
                }
                cx.notify();
            }))
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(app) = self.app_at(row).cloned() else {
            return div().into_any_element();
        };
        let logical = self.logical_column(col);
        let tokens = theme::tokens(cx);
        let strings = self.locale.strings();
        match logical {
            0 => h_flex()
                .h_full()
                .items_center()
                .gap(metrics::SPACE_2)
                .min_w_0()
                .child(app_icon(
                    &app.name,
                    self.icons.get(&app.id),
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
                        .child(app.name.clone()),
                )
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
                .into_any_element(),
            _ => h_flex()
                .h_full()
                .items_center()
                .w_full()
                .min_w_0()
                .text_size(metrics::FONT_MD)
                .text_color(tokens.text_muted)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(self.cell_text(row, col).unwrap_or_default()),
                )
                .into_any_element(),
        }
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let motion = theme::motion_spec(theme::effective_motion(cx));
        let now = cx.background_executor().now();
        let frame = self.row_frame(row_ix, motion, now);
        let view_id = cx.entity().entity_id();
        if frame.active {
            theme::request_render_frame(window, view_id);
        }
        let id = self
            .app_id_at(row_ix)
            .map(row_motion::stable_row_hash)
            .unwrap_or(row_ix as u64);
        let mut row = div().id(("app-row", id));
        if let Some(app) = self.app_at(row_ix).cloned() {
            row = row.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |table, event: &MouseDownEvent, _window, cx| {
                    table.set_selected_row(row_ix, cx);
                    table.delegate_mut().pending_context_menu = Some((app.clone(), event.position));
                    cx.notify();
                }),
            );
        }
        let selected = self
            .app_id_at(row_ix)
            .is_some_and(|app_id| self.selected_id.as_deref() == Some(app_id));
        if selected {
            let tokens = theme::tokens(cx);
            row = row.relative().child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(metrics::TABLE_SELECTION_MARKER)
                    .bg(tokens.accent),
            );
        }
        if frame.opacity < 1.0 {
            row = row.opacity(frame.opacity);
        }
        if frame.offset != px(0.) {
            row = row.relative().top(frame.offset);
        }
        row
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        h_flex()
            .size_full()
            .items_center()
            .justify_center()
            .text_size(metrics::FONT_MD)
            .text_color(tokens.text_muted)
            .child(self.locale.strings().no_results_title.clone())
    }

    fn loading(&self, _: &App) -> bool {
        false
    }
}

/// Bind the inventory shortcuts for an application.
pub fn bind_keys(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let focus_search = "cmd-f";
    #[cfg(not(target_os = "macos"))]
    let focus_search = "ctrl-f";
    #[cfg(target_os = "macos")]
    let open_locator = "cmd-l";
    #[cfg(not(target_os = "macos"))]
    let open_locator = "ctrl-l";
    cx.bind_keys([
        KeyBinding::new(focus_search, FocusSearch, Some("UnisInventory")),
        KeyBinding::new(open_locator, OpenLocator, Some("UnisInventory")),
        KeyBinding::new("f1", ShowShortcuts, Some("UnisInventory")),
        KeyBinding::new("escape", CloseModal, Some("UnisInventory")),
        KeyBinding::new("escape", CloseModal, Some("UnisModal")),
        KeyBinding::new("delete", UninstallSelected, Some("UnisInventory")),
        KeyBinding::new("ctrl-tab", NextPage, Some("UnisInventory")),
        KeyBinding::new("ctrl-shift-tab", PreviousPage, Some("UnisInventory")),
        KeyBinding::new("ctrl-1", ShowSoftware, Some("UnisInventory")),
        KeyBinding::new("ctrl-2", ShowStoreApps, Some("UnisInventory")),
        KeyBinding::new("ctrl-3", ShowSystemComponents, Some("UnisInventory")),
        KeyBinding::new("ctrl-4", ShowUpdates, Some("UnisInventory")),
        KeyBinding::new("ctrl-5", ShowHistory, Some("UnisInventory")),
        KeyBinding::new("ctrl-6", ShowSettings, Some("UnisInventory")),
    ]);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use gpui_kit::px;
    use unis_core::{
        AppSource, ColumnWidths, EffectiveMotion, INSTALL_DATE_COLUMN_MIN_WIDTH, InstallScope,
        InstalledApp, NAME_COLUMN_MIN_WIDTH, PUBLISHER_COLUMN_MIN_WIDTH, SIZE_COLUMN_MIN_WIDTH,
        VERSION_COLUMN_MIN_WIDTH,
    };

    use crate::theme;

    use super::{
        AppCategory, AppFilter, AppSortKey, AppTable, Locale, SortDirection, fit_column_widths,
    };

    #[test]
    fn table_delegate_filters_hides_and_sorts_indices() {
        let mut table = AppTable::new(Locale::En);
        let mut system = test_app("system", "Zeta Component");
        system.system_component = true;
        let mut big = test_app("big", "Beta");
        big.estimated_size_kb = Some(2048);
        let mut small = test_app("small", "alpha");
        small.estimated_size_kb = Some(100);
        let snapshot: Arc<[InstalledApp]> = Arc::from(vec![system, big, small].into_boxed_slice());

        table.replace_snapshot(snapshot, AppFilter::new());
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.app_id_at(0), Some("small"));
        assert_eq!(table.app_id_at(1), Some("big"));

        table.set_sort(AppSortKey::Size, SortDirection::Descending);
        assert_eq!(table.app_id_at(0), Some("big"));
        assert_eq!(table.app_id_at(1), Some("small"));

        table.set_filter(AppFilter {
            query: "zeta".to_string(),
            category: AppCategory::SystemComponents,
            ..AppFilter::default()
        });
        assert_eq!(table.rows.len(), 1);
        assert_eq!(table.app_id_at(0), Some("system"));

        table.set_filter(AppFilter::new());
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.row_of_id("big"), Some(0));
        assert_eq!(table.row_of_id("system"), None);

        table.reset_sort();
        assert_eq!(table.app_id_at(0), Some("small"));
    }

    #[test]
    fn row_motion_starts_only_when_an_added_row_is_rendered() {
        let mut big = test_app("big", "Beta");
        let mut small = test_app("small", "alpha");
        small.estimated_size_kb = Some(100);
        big.estimated_size_kb = Some(2048);
        let snapshot: Arc<[InstalledApp]> = Arc::from(vec![big, small].into_boxed_slice());
        let alpha_only = AppFilter {
            query: "alpha".to_string(),
            ..Default::default()
        };

        let mut table = AppTable::new(Locale::En);
        table.replace_snapshot(snapshot, AppFilter::new());
        let start = Instant::now();
        let full = theme::motion_spec(EffectiveMotion::Full);
        table.set_filter_with_motion(alpha_only.clone(), full, start);
        table.set_filter_with_motion(AppFilter::new(), full, start);
        assert!(
            table.row_entries.is_empty(),
            "offscreen rows must not start animation state before rendering"
        );
        assert!(table.pending_row_entries.contains_key("big"));
        let entering = table.row_frame(1, full, start);
        assert!(entering.active);
        assert!(entering.opacity < 0.1);
        assert_eq!(entering.offset, full.row_offset);
        assert!(table.pending_row_entries.is_empty());
        assert!(table.row_entries.contains_key("big"));
        let settled = table.row_frame(1, full, start + Duration::from_millis(200));
        assert!(!settled.active);
        assert_eq!(settled.opacity, 1.0);
        assert!(!table.row_entries.contains_key("big"));

        let reduced = theme::motion_spec(EffectiveMotion::Reduced);
        table.set_filter_with_motion(alpha_only.clone(), reduced, start);
        table.set_filter_with_motion(AppFilter::new(), reduced, start);
        let entering = table.row_frame(1, reduced, start);
        assert!(entering.active);
        assert_eq!(entering.offset, px(0.));
        assert!(entering.opacity < 1.0);

        let off = theme::motion_spec(EffectiveMotion::Off);
        table.set_filter_with_motion(alpha_only, off, start);
        table.set_filter_with_motion(AppFilter::new(), off, start);
        assert!(table.pending_row_entries.is_empty());
        let immediate = table.row_frame(1, off, start);
        assert!(!immediate.active);
        assert_eq!(immediate.opacity, 1.0);
        assert_eq!(immediate.offset, px(0.));
    }

    const COLUMN_MINIMUMS: [u16; 5] = [
        NAME_COLUMN_MIN_WIDTH,
        PUBLISHER_COLUMN_MIN_WIDTH,
        VERSION_COLUMN_MIN_WIDTH,
        SIZE_COLUMN_MIN_WIDTH,
        INSTALL_DATE_COLUMN_MIN_WIDTH,
    ];

    fn sum_widths(widths: ColumnWidths) -> i32 {
        widths.to_array().into_iter().map(i32::from).sum()
    }

    #[test]
    fn fitted_columns_shrink_toward_their_minimums_only_when_needed() {
        let preferred = ColumnWidths::default();
        assert_eq!(fit_column_widths(preferred, 744.0), preferred);
        assert_eq!(fit_column_widths(preferred, 900.0), preferred);

        let fitted = fit_column_widths(preferred, 588.0);
        assert_eq!(fitted.to_array(), [198, 130, 83, 80, 97]);
        for (width, minimum) in fitted.to_array().into_iter().zip(COLUMN_MINIMUMS) {
            assert!(width >= minimum);
        }
        assert_eq!(sum_widths(fitted), 588);
        assert_eq!(sum_widths(fit_column_widths(preferred, 600.7)), 600);

        let minimums = ColumnWidths::from_array(COLUMN_MINIMUMS);
        assert_eq!(sum_widths(minimums), 492);
        assert_eq!(fit_column_widths(preferred, 492.0), minimums);
        assert_eq!(fit_column_widths(preferred, 300.0), minimums);
        assert_eq!(fit_column_widths(preferred, 0.0), preferred);
        assert_eq!(fit_column_widths(preferred, f32::NAN), preferred);

        let mostly_minimum = ColumnWidths::from_array([400, 100, 72, 72, 88]);
        let fitted = fit_column_widths(mostly_minimum, 500.0);
        assert_eq!(fitted.to_array(), [168, 100, 72, 72, 88]);
    }

    #[test]
    fn column_resize_trades_width_with_the_right_neighbor() {
        let mut table = AppTable::new(Locale::En);
        table.set_column_widths(ColumnWidths::default());
        table.set_available_width(Some(px(936.)));

        let reported = ColumnWidths::from_array([300, 180, 100, 92, 112]);
        let updated = table.preferred_widths_after_resize(reported);
        assert_eq!(updated.to_array(), [300, 140, 100, 92, 112]);
        table.set_column_widths(updated);

        // Size asks for 30, but Install date can only give up 24 before
        // reaching its minimum, so the divider stops there.
        let reported = ColumnWidths::from_array([300, 140, 100, 122, 112]);
        let updated = table.preferred_widths_after_resize(reported);
        assert_eq!(updated.to_array(), [300, 140, 100, 116, 88]);
        table.set_column_widths(updated);

        // Dragging further does not grow Size into unused window space.
        let reported = ColumnWidths::from_array([300, 140, 100, 180, 88]);
        assert_eq!(table.preferred_widths_after_resize(reported), updated);

        // Moving back trades the width back to Install date.
        let reported = ColumnWidths::from_array([300, 140, 100, 104, 88]);
        let updated = table.preferred_widths_after_resize(reported);
        assert_eq!(updated.to_array(), [300, 140, 100, 104, 100]);
        table.set_column_widths(updated);

        // The rightmost column has no neighbor and may use spare width.
        let reported = ColumnWidths::from_array([300, 140, 100, 104, 120]);
        let updated = table.preferred_widths_after_resize(reported);
        assert_eq!(updated.to_array(), [300, 140, 100, 104, 120]);
    }

    #[test]
    fn fitted_column_resize_preserves_unrelated_columns() {
        let mut table = AppTable::new(Locale::En);
        let preferred = ColumnWidths::default();
        table.set_column_widths(preferred);
        table.set_available_width(Some(px(588.)));
        let fitted = table.display_column_widths();
        assert_eq!(fitted.to_array(), [198, 130, 83, 80, 97]);

        let reported = ColumnWidths::from_array([228, 130, 83, 80, 97]);
        let updated = table.preferred_widths_after_resize(reported);
        table.set_column_widths(updated);
        let refitted = table.display_column_widths();
        assert_eq!(refitted.to_array(), [228, 100, 83, 80, 97]);
        assert_eq!(sum_widths(refitted), 588);
        assert!(updated.name > preferred.name);

        // Publisher is at its minimum, and the fitted table has no spare
        // width, so the divider cannot push Name wider.
        let reported = ColumnWidths::from_array([248, 100, 83, 80, 97]);
        assert_eq!(table.preferred_widths_after_resize(reported), updated);

        // A report that matches the fitted layout leaves preferences alone.
        let current = table.display_column_widths();
        assert_eq!(
            table.preferred_widths_after_resize(current),
            table.column_widths
        );

        // Widening restores the saved preferences, led by the widened column.
        table.set_available_width(Some(px(900.)));
        let restored = table.display_column_widths();
        assert!(restored.name > preferred.name);
        assert_eq!(restored.publisher, unis_core::PUBLISHER_COLUMN_MIN_WIDTH);
        assert_eq!(sum_widths(restored), sum_widths(updated));
    }

    fn test_app(id: &str, name: &str) -> InstalledApp {
        InstalledApp {
            id: id.to_string(),
            name: name.to_string(),
            version: None,
            publisher: None,
            install_location: None,
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Registry {
                hive: unis_core::RegistryHive::LocalMachine,
                view: unis_core::RegistryView::Registry64,
                key: id.to_string(),
            },
            install_scope: InstallScope::Machine,
            system_component: false,
            is_update: false,
        }
    }
}

#[cfg(test)]
mod headless_tests {
    use super::ReviewFreshness;
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use gpui_kit::component::{ActiveTheme as _, Theme, TitleBar, table::TableDelegate as _};
    use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
    use gpui_kit::{
        AppContext as _, Focusable as _, KeyDownEvent, KeyUpEvent, Keystroke, MouseButton,
        ParentElement as _, Pixels, ScrollDelta, Styled as _, TestAppContext, TextAlign, point, px,
        rems, size,
    };
    use parking_lot::Mutex;
    use unis_app::{
        AppIcon, CleanupCancellation, CleanupMode, CleanupOutcome, CleanupPhase, CleanupProgress,
        LeftoverPreviewSession, LeftoverScanPhase, LeftoverScanProgress, LeftoverSnapshotSession,
        RestorePlan, RestorePlanItem, RestoreReport,
    };
    use unis_core::{
        AccentPreference, AccentPreset, AppLanguage, AppSource, AppearanceSettings, BackupEntry,
        BackupManifest, BackupPayload, BackupSummary, BasePalettePreference, ClassifiedLeftover,
        ColorHex, ColumnWidths, EffectiveMotion, EffectiveWindowMaterial, ExitOutcome, HistoryKind,
        InstallScope, InstalledApp, LeftoverCandidate, LeftoverClass, LeftoverReason,
        LeftoverReport, LeftoverSource, LeftoverTarget, MaterialCapabilities,
        MaterialUnavailableReason, MotionPreference, OperationHistory, OwnerMatch,
        OwnerObservation, OwnerWindow, OwnershipEvidence, OwnershipLookup, PathFacts,
        PlannedUninstallCommand, RegistryHive, RegistryKeyRef, RegistryView, RemovalState,
        ResolvedTheme, SystemAppearance, SystemHighContrastColors, SystemTheme, ThemePreference,
        UiSettings, UninstallMode, UninstallPlan, UninstallReceipt, UninstallResult,
        UninstallSnapshot, UninstallVerification, WindowMaterialPreference,
        mica_unavailable_reason,
    };

    use crate::actions::{AppActions, ScanActionError, UninstallProgress};
    use crate::theme::{self, metrics};

    use super::{
        AppCategory, AppSortKey, AppTable, AppearanceSource, CancelEffect, CleanupState,
        HistoryBackend, HistoryRefresh, IconSource, InventorySource, InventoryView, LeftoverRescan,
        Locale, Modal, NoopIconSource, NoticeTone, ScanRetry, SettingsBackend, SortDirection,
        TaskOutcome, TaskOutcomeAction, TaskStage, bind_keys, cleanup_cancelled_message,
        texture_from_icon,
    };

    struct FakeSource {
        results: Mutex<VecDeque<Result<Vec<InstalledApp>, String>>>,
    }

    impl FakeSource {
        fn ok(apps: Vec<InstalledApp>) -> Self {
            Self {
                results: Mutex::new(VecDeque::from([Ok(apps)])),
            }
        }

        fn sequence(results: impl IntoIterator<Item = Result<Vec<InstalledApp>, String>>) -> Self {
            Self {
                results: Mutex::new(results.into_iter().collect()),
            }
        }
    }

    impl InventorySource for FakeSource {
        fn load(&self) -> Result<Vec<InstalledApp>, String> {
            self.results
                .lock()
                .pop_front()
                .unwrap_or_else(|| Ok(Vec::new()))
        }
    }

    struct FakeActionState {
        calls: Vec<String>,
        plan_error: Option<String>,
        baseline_available: bool,
        execute: Result<UninstallResult, String>,
        verification: UninstallVerification,
        scan: Result<LeftoverPreviewSession, ScanActionError>,
        scan_queue: VecDeque<Result<LeftoverPreviewSession, ScanActionError>>,
        verify_queue: VecDeque<Result<LeftoverPreviewSession, ScanActionError>>,
        cleaned: Vec<Vec<LeftoverTarget>>,
        clean: Result<CleanupOutcome, String>,
        backups: Result<Vec<BackupSummary>, String>,
        restore_plan: Result<RestorePlan, String>,
        restore: Result<RestoreReport, String>,
        restore_selected_calls: Vec<(String, Vec<String>, bool)>,
        delete: Result<(), String>,
        owner_windows: Result<Vec<OwnerWindow>, String>,
        owner_path: Option<Result<OwnershipLookup, String>>,
        owner_window: Option<Result<OwnershipLookup, String>>,
        pick_window: Option<Result<Option<OwnershipLookup>, String>>,
        reveal_result: Result<(), String>,
        open_appx_management: Result<(), String>,
        has_installed_uninstaller: bool,
        self_uninstall_result: Result<bool, String>,
    }

    struct FakeActions {
        state: Mutex<FakeActionState>,
    }

    impl FakeActions {
        fn new() -> Self {
            let manifest = cleanup_manifest();
            Self {
                state: Mutex::new(FakeActionState {
                    calls: Vec::new(),
                    plan_error: None,
                    baseline_available: true,
                    execute: Ok(uninstall_result(ExitOutcome::Success, Some(0))),
                    verification: UninstallVerification {
                        state: RemovalState::ConfirmedRemoved,
                        registration_present: Some(false),
                        installation_present: Some(false),
                    },
                    scan: Ok(leftover_session()),
                    scan_queue: VecDeque::new(),
                    verify_queue: VecDeque::new(),
                    cleaned: Vec::new(),
                    clean: Ok(CleanupOutcome::Completed {
                        manifest: manifest.clone(),
                        skipped_targets: 0,
                    }),
                    backups: Ok(vec![
                        backup_summary("1700000000-contoso", Some("Contoso Editor"), 2, 4096),
                        backup_summary("1700000100-fabrikam", None, 1, 512),
                    ]),
                    restore_plan: Ok(RestorePlan {
                        manifest: manifest.clone(),
                        items: vec![RestorePlanItem {
                            target: LeftoverTarget::FileSystem(PathBuf::from(
                                r"C:\Program Files\Contoso",
                            )),
                            exists: false,
                        }],
                    }),
                    restore: Ok(RestoreReport {
                        backup_id: manifest.id.clone(),
                        restored_count: 1,
                        overwritten_count: 0,
                    }),
                    restore_selected_calls: Vec::new(),
                    delete: Ok(()),
                    owner_windows: Ok(Vec::new()),
                    owner_path: None,
                    owner_window: None,
                    pick_window: None,
                    reveal_result: Ok(()),
                    open_appx_management: Ok(()),
                    has_installed_uninstaller: false,
                    self_uninstall_result: Ok(false),
                }),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.state.lock().calls.clone()
        }

        fn set_plan_error(&self, error: &str) {
            self.state.lock().plan_error = Some(error.to_string());
        }

        fn set_baseline_available(&self, available: bool) {
            self.state.lock().baseline_available = available;
        }

        fn set_execute_result(&self, result: Result<UninstallResult, String>) {
            self.state.lock().execute = result;
        }

        fn set_verification(&self, verification: UninstallVerification) {
            self.state.lock().verification = verification;
        }

        fn set_scan_result(&self, result: Result<LeftoverPreviewSession, String>) {
            self.state.lock().scan = result.map_err(ScanActionError::Failed);
        }

        fn push_scan_result(&self, result: Result<LeftoverPreviewSession, String>) {
            self.state
                .lock()
                .scan_queue
                .push_back(result.map_err(ScanActionError::Failed));
        }

        fn set_scan_action_result(&self, result: Result<LeftoverPreviewSession, ScanActionError>) {
            self.state.lock().scan = result;
        }

        fn push_scan_action_result(&self, result: Result<LeftoverPreviewSession, ScanActionError>) {
            self.state.lock().scan_queue.push_back(result);
        }

        fn push_verify_result(&self, result: Result<LeftoverPreviewSession, String>) {
            self.state
                .lock()
                .verify_queue
                .push_back(result.map_err(ScanActionError::Failed));
        }

        fn push_verify_action_result(
            &self,
            result: Result<LeftoverPreviewSession, ScanActionError>,
        ) {
            self.state.lock().verify_queue.push_back(result);
        }

        fn cleaned_targets(&self) -> Vec<Vec<LeftoverTarget>> {
            self.state.lock().cleaned.clone()
        }

        fn set_clean_result(&self, result: Result<BackupManifest, String>) {
            self.state.lock().clean = result.map(|manifest| CleanupOutcome::Completed {
                manifest,
                skipped_targets: 0,
            });
        }

        fn set_clean_outcome(&self, result: Result<CleanupOutcome, String>) {
            self.state.lock().clean = result;
        }

        fn set_backups_result(&self, result: Result<Vec<BackupSummary>, String>) {
            self.state.lock().backups = result;
        }

        fn set_restore_plan_result(&self, result: Result<RestorePlan, String>) {
            self.state.lock().restore_plan = result;
        }

        fn set_restore_result(&self, result: Result<RestoreReport, String>) {
            self.state.lock().restore = result;
        }

        fn restore_selected_calls(&self) -> Vec<(String, Vec<String>, bool)> {
            self.state.lock().restore_selected_calls.clone()
        }

        fn set_delete_result(&self, result: Result<(), String>) {
            self.state.lock().delete = result;
        }

        fn set_owner_windows(&self, result: Result<Vec<OwnerWindow>, String>) {
            self.state.lock().owner_windows = result;
        }

        fn set_owner_path_lookup(&self, result: Result<OwnershipLookup, String>) {
            self.state.lock().owner_path = Some(result);
        }

        fn set_owner_window_lookup(&self, result: Result<OwnershipLookup, String>) {
            self.state.lock().owner_window = Some(result);
        }

        fn set_pick_window_result(&self, result: Result<Option<OwnershipLookup>, String>) {
            self.state.lock().pick_window = Some(result);
        }

        fn set_reveal_result(&self, result: Result<(), String>) {
            self.state.lock().reveal_result = result;
        }

        fn set_open_appx_management(&self, result: Result<(), String>) {
            self.state.lock().open_appx_management = result;
        }
    }

    impl AppActions for FakeActions {
        fn plan_uninstall(
            &self,
            app: &InstalledApp,
            mode: UninstallMode,
        ) -> Result<UninstallPlan, String> {
            let mut state = self.state.lock();
            state.calls.push(format!("plan:{}:{mode:?}", app.id));
            if let Some(error) = &state.plan_error {
                return Err(error.clone());
            }
            Ok(UninstallPlan {
                app_id: app.id.clone(),
                app_name: app.name.clone(),
                mode,
                command: PlannedUninstallCommand::Exe {
                    program: r"C:\Program Files\Contoso\uninstall.exe".to_string(),
                    args: if mode == UninstallMode::Silent {
                        vec!["/S".to_string()]
                    } else {
                        Vec::new()
                    },
                },
                requires_elevation: true,
            })
        }

        fn execute_uninstall(
            &self,
            plan: &UninstallPlan,
            _cancel: &AtomicBool,
            progress: &mut dyn FnMut(UninstallProgress),
        ) -> Result<UninstallResult, String> {
            let mut state = self.state.lock();
            state.calls.push(format!("execute:{}", plan.app_id));
            let result = state.execute.clone();
            drop(state);
            progress(UninstallProgress::State(unis_core::JobState::Preparing));
            progress(UninstallProgress::State(unis_core::JobState::Elevating));
            progress(UninstallProgress::ProcessStarted { pid: 4242 });
            progress(UninstallProgress::State(unis_core::JobState::WaitingExit));
            match &result {
                Ok(outcome) => progress(UninstallProgress::State(match outcome.outcome {
                    ExitOutcome::Success | ExitOutcome::SuccessRebootRequired => {
                        unis_core::JobState::Succeeded
                    }
                    ExitOutcome::UserCancelled | ExitOutcome::WaitCancelled => {
                        unis_core::JobState::Cancelled
                    }
                    ExitOutcome::Failed | ExitOutcome::TimedOut => unis_core::JobState::Failed,
                })),
                Err(_) => progress(UninstallProgress::State(unis_core::JobState::Failed)),
            }
            result
        }

        fn verify_uninstall(
            &self,
            app: &InstalledApp,
            result: &UninstallResult,
        ) -> UninstallReceipt {
            let mut state = self.state.lock();
            state.calls.push(format!("verify:{}", app.id));
            let mut receipt = UninstallReceipt::after_vendor(app, result, None, None);
            receipt.verification = state.verification.clone();
            receipt
        }

        fn capture_leftover_baseline(&self, app: &InstalledApp) -> Option<LeftoverSnapshotSession> {
            let mut state = self.state.lock();
            state.calls.push(format!("baseline:{}", app.id));
            state.baseline_available.then(|| LeftoverSnapshotSession {
                locations: unis_core::SystemLocations::default(),
                plan: unis_core::SnapshotPlan::default(),
                snapshot: UninstallSnapshot::default(),
            })
        }

        fn scan_leftovers(
            &self,
            app: &InstalledApp,
            baseline: Option<&LeftoverSnapshotSession>,
            cancel: &AtomicBool,
            progress: &mut dyn FnMut(LeftoverScanProgress),
        ) -> Result<LeftoverPreviewSession, ScanActionError> {
            let result = {
                let mut state = self.state.lock();
                state.calls.push(format!(
                    "scan:{}:{}",
                    app.id,
                    if baseline.is_some() {
                        "baseline"
                    } else {
                        "standalone"
                    }
                ));
                state
                    .scan_queue
                    .pop_front()
                    .unwrap_or_else(|| state.scan.clone())
            };
            report_fake_scan_progress(cancel, progress)?;
            result
        }

        fn scan_uninstalled_leftovers(
            &self,
            target: &str,
            cancel: &AtomicBool,
            progress: &mut dyn FnMut(LeftoverScanProgress),
        ) -> Result<LeftoverPreviewSession, ScanActionError> {
            let result = {
                let mut state = self.state.lock();
                state.calls.push(format!("scan_target:{target}"));
                state
                    .scan_queue
                    .pop_front()
                    .unwrap_or_else(|| state.scan.clone())
            };
            report_fake_scan_progress(cancel, progress)?;
            result
        }

        fn scan_global_leftovers(
            &self,
            cancel: &AtomicBool,
            progress: &mut dyn FnMut(LeftoverScanProgress),
        ) -> Result<LeftoverPreviewSession, ScanActionError> {
            let result = {
                let mut state = self.state.lock();
                state.calls.push("scan_global".to_string());
                state
                    .scan_queue
                    .pop_front()
                    .unwrap_or_else(|| state.scan.clone())
            };
            report_fake_scan_progress(cancel, progress)?;
            result
        }

        fn verify_selected_leftovers(
            &self,
            session: &LeftoverPreviewSession,
            cancel: &AtomicBool,
            progress: &mut dyn FnMut(LeftoverScanProgress),
        ) -> Result<LeftoverPreviewSession, ScanActionError> {
            let result = {
                let mut state = self.state.lock();
                state.calls.push("verify_selected".to_string());
                state
                    .verify_queue
                    .pop_front()
                    .unwrap_or_else(|| Ok(session.clone()))
            };
            report_fake_scan_progress(cancel, progress)?;
            result
        }

        fn clean_leftovers(
            &self,
            session: &LeftoverPreviewSession,
            mode: CleanupMode,
            _cancel: &AtomicBool,
            progress: &mut dyn FnMut(CleanupProgress),
        ) -> Result<CleanupOutcome, String> {
            let mut state = self.state.lock();
            state.cleaned.push(session.selected_targets());
            state.calls.push(match mode {
                CleanupMode::Backup => "clean".to_string(),
                CleanupMode::Permanent => "clean_permanent".to_string(),
            });
            let result = state.clean.clone();
            drop(state);
            progress(CleanupProgress {
                phase: CleanupPhase::CheckingOccupancy,
                completed_targets: 0,
                total_targets: session.summary().selected_count,
            });
            if mode == CleanupMode::Permanent {
                progress(CleanupProgress {
                    phase: CleanupPhase::Deleting,
                    completed_targets: 0,
                    total_targets: session.summary().selected_count,
                });
            }
            result
        }

        fn list_backups(&self) -> Result<Vec<BackupSummary>, String> {
            let mut state = self.state.lock();
            state.calls.push("list_backups".to_string());
            state.backups.clone()
        }

        fn prepare_restore(&self, backup_id: &str) -> Result<RestorePlan, String> {
            let mut state = self.state.lock();
            state.calls.push(format!("prepare_restore:{backup_id}"));
            state.restore_plan.clone()
        }

        fn restore_backup(
            &self,
            backup_id: &str,
            overwrite_existing: bool,
        ) -> Result<RestoreReport, String> {
            let mut state = self.state.lock();
            state
                .calls
                .push(format!("restore:{backup_id}:{overwrite_existing}"));
            state.restore.clone()
        }

        fn restore_backup_selected(
            &self,
            backup_id: &str,
            targets: &[LeftoverTarget],
            overwrite_existing: bool,
        ) -> Result<RestoreReport, String> {
            let mut state = self.state.lock();
            state.restore_selected_calls.push((
                backup_id.to_string(),
                targets.iter().map(crate::leftover::target_label).collect(),
                overwrite_existing,
            ));
            state
                .calls
                .push(format!("restore_selected:{backup_id}:{overwrite_existing}"));
            let mut report = state.restore.clone()?;
            if report.backup_id == backup_id {
                report.restored_count = targets.len();
            }
            Ok(report)
        }

        fn delete_backup(&self, backup_id: &str) -> Result<(), String> {
            let mut state = self.state.lock();
            state.calls.push(format!("delete:{backup_id}"));
            state.delete.clone()
        }

        fn list_owner_windows(&self) -> Result<Vec<OwnerWindow>, String> {
            let mut state = self.state.lock();
            state.calls.push("owner_windows".to_string());
            state.owner_windows.clone()
        }

        fn lookup_owner_path(&self, path: &str) -> Result<OwnershipLookup, String> {
            let mut state = self.state.lock();
            state.calls.push(format!("owner_path:{path}"));
            match &state.owner_path {
                Some(result) => result.clone(),
                None => Ok(OwnershipLookup {
                    observation: OwnerObservation::path(path, false),
                    matches: Vec::new(),
                    orphan_name: None,
                    system_host: false,
                }),
            }
        }

        fn lookup_owner_window(&self, window: &OwnerWindow) -> Result<OwnershipLookup, String> {
            let mut state = self.state.lock();
            state
                .calls
                .push(format!("owner_window:{}", window.process_id));
            match &state.owner_window {
                Some(result) => result.clone(),
                None => Ok(OwnershipLookup {
                    observation: OwnerObservation::from_window(window),
                    matches: Vec::new(),
                    orphan_name: None,
                    system_host: false,
                }),
            }
        }

        fn pick_owner_window(
            &self,
            _cancel: &AtomicBool,
            _copy: unis_app::WindowPickerCopy,
        ) -> Result<Option<OwnershipLookup>, String> {
            let mut state = self.state.lock();
            state.calls.push("pick_owner_window".to_string());
            match &state.pick_window {
                Some(result) => result.clone(),
                None => Ok(None),
            }
        }

        fn scan_associated_leftovers(
            &self,
            observation: &OwnerObservation,
            cancel: &AtomicBool,
            progress: &mut dyn FnMut(LeftoverScanProgress),
        ) -> Result<LeftoverPreviewSession, ScanActionError> {
            let label = observation
                .primary_path()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| "window".to_string());
            let result = {
                let mut state = self.state.lock();
                state.calls.push(format!("scan_associated:{label}"));
                state
                    .scan_queue
                    .pop_front()
                    .unwrap_or_else(|| state.scan.clone())
            };
            report_fake_scan_progress(cancel, progress)?;
            result
        }

        fn reveal_in_explorer(&self, path: &std::path::Path) -> Result<(), String> {
            let mut state = self.state.lock();
            state.calls.push(format!("reveal:{}", path.display()));
            state.reveal_result.clone()
        }

        fn open_appx_management(&self) -> Result<(), String> {
            let mut state = self.state.lock();
            state.calls.push("open_appx_management".to_string());
            state.open_appx_management.clone()
        }

        fn has_installed_uninstaller(&self) -> bool {
            self.state.lock().has_installed_uninstaller
        }

        fn perform_self_uninstall(&self) -> Result<bool, String> {
            let mut state = self.state.lock();
            state.calls.push("self_uninstall".to_string());
            state.self_uninstall_result.clone()
        }

        fn open_registry_key(&self, reg_path: &str) -> Result<(), String> {
            let mut state = self.state.lock();
            state.calls.push(format!("open_regedit:{reg_path}"));
            Ok(())
        }

        fn apply_cli_path(&self, enabled: bool) -> Result<(), String> {
            let mut state = self.state.lock();
            state.calls.push(format!("cli_path:{enabled}"));
            Ok(())
        }

        fn apply_explorer_context_menu(&self, enabled: bool) -> Result<(), String> {
            let mut state = self.state.lock();
            state.calls.push(format!("explorer_menu:{enabled}"));
            Ok(())
        }

        fn export_inventory(
            &self,
            apps: &[InstalledApp],
            format: unis_core::ExportFormat,
        ) -> Result<PathBuf, String> {
            let mut state = self.state.lock();
            state
                .calls
                .push(format!("export:{}:{}", format.extension(), apps.len()));
            Ok(PathBuf::from(format!(
                r"C:\Users\Contoso\Downloads\unis-apps.{}",
                format.extension()
            )))
        }

        fn remove_appx_package(
            &self,
            full_name: &str,
            policy: &unis_core::HighRiskSettings,
        ) -> Result<UninstallReceipt, String> {
            let mut state = self.state.lock();
            state.calls.push(format!("remove_appx:{full_name}"));
            if !policy.allow_appx_removal {
                return Err("permission denied: allow_appx_removal is off".to_string());
            }
            Ok(UninstallReceipt {
                app_id: format!("appx:{full_name}"),
                app_name: "Contoso Store".to_string(),
                install_location: None,
                outcome: ExitOutcome::Success,
                exit_code: Some(0),
                elevated: false,
                process_left_running: false,
                verification: UninstallVerification {
                    state: RemovalState::ConfirmedRemoved,
                    registration_present: Some(false),
                    installation_present: None,
                },
                cleanup: unis_core::CleanupReceipt::default(),
                irreversible_changes: vec![unis_core::IrreversibleChange::VendorUninstaller],
            })
        }
    }

    fn report_fake_scan_progress(
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<(), ScanActionError> {
        progress(LeftoverScanProgress {
            phase: LeftoverScanPhase::Discovering,
            phase_index: 0,
            phase_count: 4,
            completed_units: 1,
            total_units: 3,
            entries_examined: 0,
            candidates_found: 0,
            current_location: Some(
                r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall".to_string(),
            ),
        });
        if cancel.load(Ordering::SeqCst) {
            return Err(ScanActionError::Cancelled(LeftoverScanPhase::Discovering));
        }
        progress(LeftoverScanProgress {
            phase: LeftoverScanPhase::ScanningFiles,
            phase_index: 2,
            phase_count: 4,
            completed_units: 1,
            total_units: 2,
            entries_examined: 48,
            candidates_found: 2,
            current_location: Some(r"C:\Program Files\Contoso".to_string()),
        });
        if cancel.load(Ordering::SeqCst) {
            return Err(ScanActionError::Cancelled(LeftoverScanPhase::ScanningFiles));
        }
        Ok(())
    }

    fn uninstall_result(outcome: ExitOutcome, exit_code: Option<u32>) -> UninstallResult {
        UninstallResult {
            app_id: "contoso".to_string(),
            app_name: "Contoso Editor".to_string(),
            mode: UninstallMode::Silent,
            outcome,
            exit_code,
            elevated: true,
            process_left_running: false,
        }
    }

    fn backup_summary(
        id: &str,
        app_name: Option<&str>,
        entry_count: usize,
        total_size_bytes: u64,
    ) -> BackupSummary {
        BackupSummary {
            id: id.to_string(),
            created_at: 1_700_000_000,
            app_name: app_name.map(str::to_string),
            entry_count,
            total_size_bytes,
        }
    }

    fn cleanup_manifest() -> BackupManifest {
        let mut manifest = BackupManifest::new("1700000000-contoso", 1_700_000_000);
        manifest.app_id = Some("contoso".to_string());
        manifest.app_name = Some("Contoso Editor".to_string());
        manifest.entries.push(BackupEntry {
            target: LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso")),
            captured_at: 1_700_000_000,
            payload: BackupPayload::File {
                stored_path: "files/0001".to_string(),
                size_bytes: 2 * 1024 * 1024,
                sha256: unis_core::sha256_hex(b"contoso"),
                modified_unix: None,
            },
        });
        manifest
    }

    fn leftover_report() -> LeftoverReport {
        fn item(
            target: LeftoverTarget,
            source: LeftoverSource,
            ownership: OwnershipEvidence,
            classification: LeftoverClass,
            reason: LeftoverReason,
            size: Option<u64>,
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
                observed_size_bytes: size,
            }
        }
        LeftoverReport {
            app_id: "contoso".to_string(),
            app_name: "Contoso Editor".to_string(),
            items: vec![
                item(
                    LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso")),
                    LeftoverSource::InstallLocation,
                    OwnershipEvidence::RegisteredInstallLocation,
                    LeftoverClass::SafeToClean,
                    LeftoverReason::RegisteredInstallLocation,
                    Some(2 * 1024 * 1024),
                ),
                item(
                    LeftoverTarget::RegistryKey(RegistryKeyRef::new(
                        RegistryHive::CurrentUser,
                        RegistryView::Registry64,
                        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso",
                    )),
                    LeftoverSource::UninstallRegistryKey,
                    OwnershipEvidence::RegisteredUninstallEntry,
                    LeftoverClass::SafeToClean,
                    LeftoverReason::RegisteredUninstallKey,
                    None,
                ),
                item(
                    LeftoverTarget::FileSystem(PathBuf::from(
                        r"C:\Users\Contoso\AppData\Local\Contoso",
                    )),
                    LeftoverSource::ApplicationData,
                    OwnershipEvidence::NameMatch,
                    LeftoverClass::NeedsReview,
                    LeftoverReason::NameMatchRequiresReview,
                    Some(4096),
                ),
                item(
                    LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso\link")),
                    LeftoverSource::InstallLocation,
                    OwnershipEvidence::RegisteredInstallLocation,
                    LeftoverClass::Protected,
                    LeftoverReason::ReparsePoint,
                    Some(1024),
                ),
            ],
            diff: None,
        }
    }

    fn leftover_session() -> LeftoverPreviewSession {
        LeftoverPreviewSession::from_report(&leftover_report())
    }

    fn leftover_session_filtered(keep: impl Fn(&LeftoverTarget) -> bool) -> LeftoverPreviewSession {
        let mut report = leftover_report();
        report.items.retain(|item| keep(&item.candidate.target));
        LeftoverPreviewSession::from_report(&report)
    }

    fn global_leftover_report() -> LeftoverReport {
        fn review(
            target: LeftoverTarget,
            source: LeftoverSource,
            size: Option<u64>,
        ) -> ClassifiedLeftover {
            ClassifiedLeftover {
                candidate: LeftoverCandidate {
                    target,
                    source,
                    ownership: OwnershipEvidence::NameMatch,
                    path_facts: Some(PathFacts::default()),
                },
                classification: LeftoverClass::NeedsReview,
                reason: LeftoverReason::NameMatchRequiresReview,
                observed_size_bytes: size,
            }
        }
        LeftoverReport {
            app_id: unis_core::GLOBAL_SCAN_APP_ID.to_string(),
            app_name: unis_core::GLOBAL_SCAN_APP_NAME.to_string(),
            items: vec![
                review(
                    LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\OldApp")),
                    LeftoverSource::InstallLocation,
                    Some(3 * 1024 * 1024),
                ),
                review(
                    LeftoverTarget::FileSystem(PathBuf::from(
                        r"C:\Users\Contoso\AppData\Local\OldApp",
                    )),
                    LeftoverSource::ApplicationData,
                    Some(4096),
                ),
            ],
            diff: None,
        }
    }

    fn global_leftover_session() -> LeftoverPreviewSession {
        LeftoverPreviewSession::from_report(&global_leftover_report())
    }

    fn global_leftover_session_filtered(
        keep: impl Fn(&LeftoverTarget) -> bool,
    ) -> LeftoverPreviewSession {
        let mut report = global_leftover_report();
        report.items.retain(|item| keep(&item.candidate.target));
        LeftoverPreviewSession::from_report(&report)
    }

    fn app(id: &str, name: &str) -> InstalledApp {
        InstalledApp {
            id: id.to_string(),
            name: name.to_string(),
            version: None,
            publisher: None,
            install_location: None,
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Registry {
                hive: RegistryHive::LocalMachine,
                view: RegistryView::Registry64,
                key: id.to_string(),
            },
            install_scope: InstallScope::Machine,
            system_component: false,
            is_update: false,
        }
    }

    fn fixture_apps() -> Vec<InstalledApp> {
        let mut contoso = app("contoso", "Contoso Editor");
        contoso.version = Some("2.4.1".to_string());
        contoso.publisher = Some("Contoso Labs".to_string());
        contoso.install_location = Some(PathBuf::from(r"C:\Program Files\Contoso"));
        contoso.uninstall_string = Some(r"C:\Program Files\Contoso\uninstall.exe".to_string());
        contoso.quiet_uninstall_string =
            Some(r"C:\Program Files\Contoso\uninstall.exe /S".to_string());
        contoso.estimated_size_kb = Some(20_480);
        contoso.install_date = Some("20260102".to_string());

        let mut fabrikam = app("fabrikam", "Fabrikam Viewer");
        fabrikam.publisher = Some("Fabrikam".to_string());
        fabrikam.version = Some("1.0".to_string());
        fabrikam.install_scope = InstallScope::CurrentUser;
        fabrikam.estimated_size_kb = Some(512);

        let mut system = app("system", "Windows System Component");
        system.system_component = true;
        let mut update = app("update", "Security Update KB123456");
        update.is_update = true;

        vec![contoso, fabrikam, system, update]
    }

    fn open_view(
        cx: &mut TestAppContext,
        source: FakeSource,
        locale: Locale,
    ) -> (
        gpui_kit::Entity<InventoryView>,
        &mut gpui_kit::VisualTestContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
        });
        cx.add_window_view(move |window, cx| {
            InventoryView::new_with_sources(
                window,
                cx,
                Arc::new(source),
                Arc::new(NoopIconSource),
                locale,
            )
        })
    }

    fn open_view_with_actions(
        cx: &mut TestAppContext,
        source: FakeSource,
        actions: Arc<FakeActions>,
        locale: Locale,
    ) -> (
        gpui_kit::Entity<InventoryView>,
        &mut gpui_kit::VisualTestContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
        });
        cx.add_window_view(move |window, cx| {
            InventoryView::new_with_actions(
                window,
                cx,
                Arc::new(source),
                Arc::new(NoopIconSource),
                actions,
                locale,
            )
        })
    }

    struct MemorySettingsState {
        load: Result<UiSettings, String>,
        saves: Vec<UiSettings>,
        resets: usize,
        save_error: Option<String>,
    }

    struct MemorySettingsBackend {
        state: Mutex<MemorySettingsState>,
    }

    impl MemorySettingsBackend {
        fn with_settings(settings: UiSettings) -> Self {
            Self {
                state: Mutex::new(MemorySettingsState {
                    load: Ok(settings),
                    saves: Vec::new(),
                    resets: 0,
                    save_error: None,
                }),
            }
        }

        fn default() -> Self {
            Self::with_settings(UiSettings::default())
        }

        fn failing_load(error: &str) -> Self {
            Self {
                state: Mutex::new(MemorySettingsState {
                    load: Err(error.to_string()),
                    saves: Vec::new(),
                    resets: 0,
                    save_error: None,
                }),
            }
        }

        fn set_save_error(&self, error: Option<&str>) {
            self.state.lock().save_error = error.map(str::to_string);
        }

        fn last_saved(&self) -> Option<UiSettings> {
            self.state.lock().saves.last().cloned()
        }

        fn saved(&self) -> Vec<UiSettings> {
            self.state.lock().saves.clone()
        }

        fn resets(&self) -> usize {
            self.state.lock().resets
        }
    }

    impl SettingsBackend for MemorySettingsBackend {
        fn load(&self) -> Result<UiSettings, String> {
            self.state.lock().load.clone()
        }

        fn save(&self, settings: &UiSettings) -> Result<(), String> {
            let mut state = self.state.lock();
            if let Some(error) = &state.save_error {
                return Err(error.clone());
            }
            state.saves.push(settings.clone().normalized());
            Ok(())
        }

        fn reset(&self) -> Result<(), String> {
            self.state.lock().resets += 1;
            Ok(())
        }
    }

    struct MemoryHistoryState {
        load: Result<HistoryRefresh, String>,
        record_error: Option<String>,
        recorded: Vec<HistoryKind>,
    }

    struct MemoryHistoryBackend {
        state: Mutex<MemoryHistoryState>,
    }

    impl MemoryHistoryBackend {
        fn new(refresh: HistoryRefresh) -> Self {
            Self {
                state: Mutex::new(MemoryHistoryState {
                    load: Ok(refresh),
                    record_error: None,
                    recorded: Vec::new(),
                }),
            }
        }

        fn empty() -> Self {
            Self::new(HistoryRefresh {
                history: OperationHistory::default(),
                utc_offset_seconds: 8 * 3_600,
                rechecked: 0,
            })
        }

        fn failing_load(error: &str) -> Self {
            Self {
                state: Mutex::new(MemoryHistoryState {
                    load: Err(error.to_string()),
                    record_error: None,
                    recorded: Vec::new(),
                }),
            }
        }

        fn recorded(&self) -> Vec<HistoryKind> {
            self.state.lock().recorded.clone()
        }
    }

    impl HistoryBackend for MemoryHistoryBackend {
        fn load(&self) -> Result<HistoryRefresh, String> {
            self.state.lock().load.clone()
        }

        fn record(&self, kind: HistoryKind) -> Result<HistoryRefresh, String> {
            let mut state = self.state.lock();
            if let Some(error) = &state.record_error {
                return Err(error.clone());
            }
            state.recorded.push(kind.clone());
            let mut refreshed = state.load.clone().unwrap_or(HistoryRefresh {
                history: OperationHistory::default(),
                utc_offset_seconds: 0,
                rechecked: 0,
            });
            let timestamp = refreshed
                .history
                .entries
                .iter()
                .map(|entry| entry.timestamp)
                .max()
                .unwrap_or(1_700_000_000)
                + 1;
            refreshed.history.push(timestamp, kind);
            state.load = Ok(refreshed.clone());
            Ok(refreshed)
        }
    }

    fn open_view_with_history(
        cx: &mut TestAppContext,
        source: FakeSource,
        actions: Arc<FakeActions>,
        locale: Locale,
        history: Arc<MemoryHistoryBackend>,
    ) -> (
        gpui_kit::Entity<InventoryView>,
        &mut gpui_kit::VisualTestContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
        });
        cx.add_window_view(move |window, cx| {
            InventoryView::new_with_history(
                window,
                cx,
                Arc::new(source),
                Arc::new(NoopIconSource),
                actions,
                locale,
                history,
            )
        })
    }

    fn open_view_with_settings(
        cx: &mut TestAppContext,
        source: FakeSource,
        actions: Arc<FakeActions>,
        locale: Locale,
        settings: Arc<MemorySettingsBackend>,
    ) -> (
        gpui_kit::Entity<InventoryView>,
        &mut gpui_kit::VisualTestContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
        });
        cx.add_window_view(move |window, cx| {
            InventoryView::new_with_settings(
                window,
                cx,
                Arc::new(source),
                Arc::new(NoopIconSource),
                actions,
                locale,
                settings,
            )
        })
    }

    #[derive(Clone)]
    struct SharedAppearanceSource {
        state: Arc<Mutex<SystemAppearance>>,
    }

    impl SharedAppearanceSource {
        fn new(appearance: SystemAppearance) -> Self {
            Self {
                state: Arc::new(Mutex::new(appearance)),
            }
        }

        fn set(&self, appearance: SystemAppearance) {
            *self.state.lock() = appearance;
        }
    }

    impl AppearanceSource for SharedAppearanceSource {
        fn snapshot(&self) -> SystemAppearance {
            *self.state.lock()
        }
    }

    fn supported_mica_system() -> SystemAppearance {
        SystemAppearance {
            theme: SystemTheme::Light,
            accent: ColorHex::from_rgb(0x00, 0x67, 0xC0),
            transparency_enabled: true,
            animations_enabled: true,
            high_contrast: None,
            materials: MaterialCapabilities {
                mica_unavailable: None,
            },
        }
    }

    fn open_view_with_appearance(
        cx: &mut TestAppContext,
        source: FakeSource,
        actions: Arc<FakeActions>,
        locale: Locale,
        settings: Arc<MemorySettingsBackend>,
        appearance: SharedAppearanceSource,
    ) -> (
        gpui_kit::Entity<InventoryView>,
        &mut gpui_kit::VisualTestContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
        });
        cx.add_window_view(move |window, cx| {
            InventoryView::new_with_settings_and_appearance(
                window,
                cx,
                Arc::new(source),
                Arc::new(NoopIconSource),
                actions,
                locale,
                settings,
                Arc::new(appearance),
            )
        })
    }

    fn tall_settings_window(cx: &mut gpui_kit::VisualTestContext) {
        let handle = cx.windows()[0];
        cx.simulate_window_resize(handle, size(px(1000.), px(2000.)));
        cx.update(|window, cx| window.render_frame(cx));
    }

    fn open_settings_panel(cx: &mut gpui_kit::VisualTestContext) {
        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
            window.click("settings-cat-appearance", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
    }

    fn pump_appearance(cx: &mut gpui_kit::VisualTestContext) {
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
    }

    struct CaptureFrame {
        content: gpui_kit::Entity<InventoryView>,
        width: Pixels,
        height: Pixels,
    }

    impl gpui_kit::Render for CaptureFrame {
        fn render(
            &mut self,
            _: &mut gpui_kit::Window,
            _: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            gpui_kit::div()
                .w(self.width)
                .h(self.height)
                .child(self.content.clone())
        }
    }

    struct CaptureKeepAlive;

    impl gpui_kit::Render for CaptureKeepAlive {
        fn render(
            &mut self,
            _: &mut gpui_kit::Window,
            _: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            gpui_kit::div().size_full()
        }
    }

    #[test]
    #[ignore = "renders real GPUI windows and writes fictional-data screenshots"]
    fn render_appearance_screenshots() {
        let output = PathBuf::from(
            std::env::var("UNIS_SCREENSHOT_DIR")
                .expect("set UNIS_SCREENSHOT_DIR to the screenshot output directory"),
        );
        let outcome = Arc::new(Mutex::new(None));
        let outcome_for_app = outcome.clone();

        gpui_kit::application()
            .with_assets(gpui_kit::assets::AllAssets)
            .run(move |cx| {
                gpui_kit::init(cx);
                bind_keys(cx);
                gpui_kit::open_window(
                    gpui_kit::WindowOptions {
                        window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds {
                            origin: Default::default(),
                            size: size(px(1.), px(1.)),
                        })),
                        show: false,
                        ..Default::default()
                    },
                    cx,
                    |_, cx| cx.new(|_| CaptureKeepAlive),
                )
                .detach();
                cx.spawn(async move |cx| {
                    let result = render_all_appearance_screenshots(cx, &output).await;
                    *outcome_for_app.lock() = Some(result);
                    cx.update(|cx| cx.quit());
                })
                .detach();
            });

        outcome
            .lock()
            .take()
            .expect("capture task should finish")
            .expect("appearance screenshots should render");
    }

    struct CaptureWindow {
        handle: gpui_kit::AnyWindowHandle,
        appearance: SharedAppearanceSource,
        content: gpui_kit::Entity<InventoryView>,
        platform_scale: f32,
    }

    const CAPTURE_WIDTH: f32 = 1100.;
    const CAPTURE_HEIGHT: f32 = 720.;

    async fn render_all_appearance_screenshots(
        cx: &mut gpui_kit::AsyncApp,
        output: &std::path::Path,
    ) -> Result<(), String> {
        let window = open_capture_window(
            cx,
            Locale::ZhCn,
            UiSettings::default(),
            supported_mica_system(),
        )
        .await?;
        set_capture_scale(cx, &window, 1.0).await?;
        open_settings(cx, &window).await?;
        scroll_control_to_top(cx, &window, "settings-theme-system", 104.).await?;
        save_capture(
            cx,
            &window,
            output.join("appearance-zh-light-windows11-mica.png"),
            1.0,
        )?;
        scroll_control_to_top(cx, &window, "settings-material-system", 100.).await?;
        save_capture(
            cx,
            &window,
            output.join("appearance-zh-light-settings-motion.png"),
            1.0,
        )?;
        scroll_control_to_top(cx, &window, "settings-base-neutral", 110.).await?;
        save_capture(
            cx,
            &window,
            output.join("appearance-zh-light-base-tone-previews.png"),
            1.0,
        )?;
        click_capture(cx, &window, "settings-theme-dark").await?;
        click_capture(cx, &window, "settings-base-warm").await?;
        click_capture(cx, &window, "settings-accent-violet").await?;
        scroll_control_to_top(cx, &window, "settings-theme-system", 104.).await?;
        save_capture(
            cx,
            &window,
            output.join("appearance-zh-dark-warm-violet.png"),
            1.0,
        )?;
        click_capture(cx, &window, "settings-reset-appearance").await?;
        scroll_control_to_top(cx, &window, "settings-theme-system", 104.).await?;

        window.appearance.set(SystemAppearance {
            theme: SystemTheme::Light,
            accent: ColorHex::from_rgb(0x00, 0x67, 0xC0),
            transparency_enabled: true,
            animations_enabled: false,
            high_contrast: None,
            materials: MaterialCapabilities {
                mica_unavailable: Some(MaterialUnavailableReason::UnsupportedWindowsVersion),
            },
        });
        wait(cx, 350).await;
        scroll_control_to_top(cx, &window, "settings-material-system", 100.).await?;
        save_capture(
            cx,
            &window,
            output.join("appearance-windows10-solid-fallback-zh-light.png"),
            1.0,
        )?;

        window.appearance.set(supported_mica_system());
        wait(cx, 350).await;
        save_capture(
            cx,
            &window,
            output.join("appearance-windows11-real-mica-zh-light.png"),
            1.0,
        )?;

        window.appearance.set(SystemAppearance {
            high_contrast: Some(SystemHighContrastColors::default()),
            ..supported_mica_system()
        });
        wait(cx, 350).await;
        scroll_settings(cx, &window, -5_000.).await?;
        save_capture(
            cx,
            &window,
            output.join("appearance-high-contrast-override-zh.png"),
            1.0,
        )?;
        click_capture(cx, &window, "settings-motion-reduced").await?;
        scroll_control_to_top(cx, &window, "settings-material-system", 100.).await?;
        save_capture(
            cx,
            &window,
            output.join("appearance-high-contrast-motion-adjusted-zh.png"),
            1.0,
        )?;

        window.appearance.set(SystemAppearance {
            animations_enabled: false,
            ..supported_mica_system()
        });
        wait(cx, 350).await;
        click_capture(cx, &window, "settings-motion-system").await?;
        scroll_control_to_top(cx, &window, "settings-motion-system", 100.).await?;
        save_capture(
            cx,
            &window,
            output.join("appearance-follow-windows-animation-off-zh-light.png"),
            1.0,
        )?;
        close_capture_window(cx, window).await?;

        let custom_settings = UiSettings {
            language: Some(AppLanguage::En),
            theme: ThemePreference::Dark,
            base_palette: BasePalettePreference::Custom(ColorHex::from_rgb(0x8A, 0x6A, 0x3D)),
            accent: AccentPreference::Custom(ColorHex::from_rgb(0xFF, 0xF8, 0x00)),
            motion: MotionPreference::Full,
            ..UiSettings::default()
        };
        let window =
            open_capture_window(cx, Locale::En, custom_settings, supported_mica_system()).await?;
        set_capture_scale(cx, &window, 1.0).await?;
        open_settings(cx, &window).await?;
        scroll_control_to_top(cx, &window, "settings-accent-system", 64.).await?;
        save_capture(
            cx,
            &window,
            output.join("appearance-en-dark-custom-colors.png"),
            1.0,
        )?;
        click_capture(cx, &window, "settings-motion-reduced").await?;
        scroll_control_to_top(cx, &window, "settings-motion-system", 100.).await?;
        save_capture(
            cx,
            &window,
            output.join("appearance-motion-reduced-en-dark.png"),
            1.0,
        )?;
        click_capture(cx, &window, "settings-motion-off").await?;
        scroll_control_to_top(cx, &window, "settings-motion-system", 100.).await?;
        save_capture(
            cx,
            &window,
            output.join("appearance-motion-off-en-dark.png"),
            1.0,
        )?;
        close_capture_window(cx, window).await?;

        let reset_settings = UiSettings {
            language: Some(AppLanguage::En),
            theme: ThemePreference::Dark,
            base_palette: BasePalettePreference::Warm,
            accent: AccentPreference::Preset(AccentPreset::Violet),
            motion: MotionPreference::Off,
            include_system_and_updates: true,
            column_widths: ColumnWidths::from_array([340, 220, 120, 100, 130]),
            ..UiSettings::default()
        };
        let window =
            open_capture_window(cx, Locale::En, reset_settings, supported_mica_system()).await?;
        set_capture_scale(cx, &window, 1.0).await?;
        open_settings(cx, &window).await?;
        click_capture(cx, &window, "settings-reset-appearance").await?;
        scroll_control_to_top(cx, &window, "settings-theme-system", 104.).await?;
        save_capture(
            cx,
            &window,
            output.join("appearance-reset-preserves-other-settings-en.png"),
            1.0,
        )?;
        close_capture_window(cx, window).await?;

        for (scale, name) in [
            (1.0, "appearance-en-100.png"),
            (1.25, "appearance-en-125.png"),
            (1.5, "appearance-en-150.png"),
            (2.0, "appearance-en-200.png"),
        ] {
            let settings = UiSettings {
                language: Some(AppLanguage::En),
                motion: MotionPreference::Full,
                ..UiSettings::default()
            };
            let window =
                open_capture_window(cx, Locale::En, settings, supported_mica_system()).await?;
            set_capture_scale(cx, &window, scale).await?;
            open_settings(cx, &window).await?;
            scroll_control_to_top(cx, &window, "settings-theme-system", 104.).await?;
            save_capture(cx, &window, output.join(name), scale)?;
            close_capture_window(cx, window).await?;
        }

        let window = open_capture_window(
            cx,
            Locale::ZhCn,
            UiSettings::default(),
            supported_mica_system(),
        )
        .await?;
        set_capture_scale(cx, &window, 1.0).await?;
        save_capture(
            cx,
            &window,
            output.join("appearance-inventory-zh-light.png"),
            1.0,
        )?;
        close_capture_window(cx, window).await?;

        let inventory_settings = UiSettings {
            language: Some(AppLanguage::En),
            theme: ThemePreference::Dark,
            base_palette: BasePalettePreference::Warm,
            accent: AccentPreference::Preset(AccentPreset::Violet),
            motion: MotionPreference::Reduced,
            include_system_and_updates: true,
            ..UiSettings::default()
        };
        let window =
            open_capture_window(cx, Locale::En, inventory_settings, supported_mica_system())
                .await?;
        set_capture_scale(cx, &window, 1.0).await?;
        save_capture(
            cx,
            &window,
            output.join("appearance-inventory-en-dark.png"),
            1.0,
        )?;
        cx.update_window(window.handle, |_, window, cx| {
            window.click("nav-system-components", cx);
            window.render_frame(cx);
        })
        .map_err(|error| format!("opening system components for capture: {error}"))?;
        wait(cx, 260).await;
        save_capture(
            cx,
            &window,
            output.join("appearance-inventory-en-dark-system-components.png"),
            1.0,
        )?;
        close_capture_window(cx, window).await
    }

    async fn open_capture_window(
        cx: &mut gpui_kit::AsyncApp,
        locale: Locale,
        settings: UiSettings,
        system: SystemAppearance,
    ) -> Result<CaptureWindow, String> {
        let backend = Arc::new(MemorySettingsBackend::with_settings(settings));
        let appearance = SharedAppearanceSource::new(system);
        let content_appearance = appearance.clone();
        let content_slot: Arc<parking_lot::Mutex<Option<gpui_kit::Entity<InventoryView>>>> =
            Arc::new(parking_lot::Mutex::new(None));
        let content_slot_for_build = content_slot.clone();
        let options = gpui_kit::WindowOptions {
            window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds {
                origin: Default::default(),
                size: size(px(CAPTURE_WIDTH), px(CAPTURE_HEIGHT)),
            })),
            show: false,
            ..TitleBar::window_options()
        };
        let opening = cx.update(|cx| {
            gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title("unis");
                Theme::sync_system_appearance(Some(window), cx);
                let content = cx.new(|cx| {
                    InventoryView::new_with_settings_and_appearance(
                        window,
                        cx,
                        Arc::new(FakeSource::ok(fixture_apps())),
                        Arc::new(NoopIconSource),
                        Arc::new(FakeActions::new()),
                        locale,
                        backend,
                        Arc::new(content_appearance),
                    )
                });
                content.update(cx, |view, _| {
                    view.capture_viewport = Some(size(px(CAPTURE_WIDTH), px(CAPTURE_HEIGHT)));
                });
                content_slot_for_build.lock().replace(content.clone());
                cx.new(|_| CaptureFrame {
                    content,
                    width: px(CAPTURE_WIDTH),
                    height: px(CAPTURE_HEIGHT),
                })
            })
        });
        let (handle, _) = opening
            .await
            .map_err(|error| format!("opening capture window: {error}"))?;
        wait(cx, 450).await;
        let platform_scale = cx
            .update_window(handle, |_, window, _| window.scale_factor())
            .map_err(|error| format!("reading capture scale: {error}"))?;
        let content = content_slot
            .lock()
            .take()
            .expect("capture content is created with the window");
        Ok(CaptureWindow {
            handle,
            appearance,
            content,
            platform_scale,
        })
    }

    async fn close_capture_window(
        cx: &mut gpui_kit::AsyncApp,
        window: CaptureWindow,
    ) -> Result<(), String> {
        cx.update_window(window.handle, |_, window, _| window.remove_window())
            .map_err(|error| format!("closing capture window: {error}"))?;
        wait(cx, 180).await;
        Ok(())
    }

    async fn set_capture_scale(
        cx: &mut gpui_kit::AsyncApp,
        window: &CaptureWindow,
        scale: f32,
    ) -> Result<(), String> {
        let logical_width = (CAPTURE_WIDTH * scale / window.platform_scale).max(CAPTURE_WIDTH);
        let logical_height = (CAPTURE_HEIGHT * scale / window.platform_scale).max(CAPTURE_HEIGHT);
        cx.update_window(window.handle, |_, window, _| {
            window.resize(size(px(logical_width), px(logical_height)));
            window.refresh();
        })
        .map_err(|error| format!("resizing capture window: {error}"))?;
        for _ in 0..80 {
            wait(cx, 25).await;
            let settled = cx
                .update_window(window.handle, |_, window, _| {
                    let viewport = window.viewport_size();
                    (f32::from(viewport.width) - logical_width).abs() <= 1.5
                        && (f32::from(viewport.height) - logical_height).abs() <= 1.5
                })
                .map_err(|error| format!("measuring capture window: {error}"))?;
            if settled {
                break;
            }
        }
        cx.update_window(window.handle, |_, window, cx| {
            window.set_scale_factor(scale);
            window.refresh();
            window.render_frame(cx);
        })
        .map_err(|error| format!("scaling capture window: {error}"))?;
        wait(cx, 80).await;
        Ok(())
    }

    async fn open_settings(
        cx: &mut gpui_kit::AsyncApp,
        window: &CaptureWindow,
    ) -> Result<(), String> {
        cx.update_window(window.handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("nav-settings", cx);
            window.render_frame(cx);
            window.click("settings-cat-appearance", cx);
            window.render_frame(cx);
        })
        .map_err(|error| format!("opening settings: {error}"))?;
        wait(cx, 280).await;
        Ok(())
    }

    async fn scroll_settings(
        cx: &mut gpui_kit::AsyncApp,
        window: &CaptureWindow,
        downwards: f32,
    ) -> Result<(), String> {
        let content = window.content.clone();
        cx.update_window(window.handle, move |_, window, cx| {
            window.render_frame(cx);
            let current = content.read(cx).settings_scroll.offset().y;
            set_capture_settings_offset(&content, window, cx, current - px(downwards));
            window.render_frame(cx);
        })
        .map_err(|error| format!("scrolling settings: {error}"))?;
        wait(cx, 80).await;
        Ok(())
    }

    async fn scroll_control_to_top(
        cx: &mut gpui_kit::AsyncApp,
        window: &CaptureWindow,
        id: &'static str,
        gap_above: f32,
    ) -> Result<(), String> {
        scroll_settings(cx, window, -5_000.).await?;
        let content = window.content.clone();
        cx.update_window(window.handle, move |_, window, cx| {
            window.render_frame(cx);
            let body = window.find("settings-scroll-body").bounds();
            let target = window.find(id).bounds();
            let offset = body.origin.y - target.origin.y + px(gap_above);
            let current = content.read(cx).settings_scroll.offset().y;
            set_capture_settings_offset(&content, window, cx, current + offset);
            window.render_frame(cx);
        })
        .map_err(|error| format!("positioning {id}: {error}"))?;
        wait(cx, 80).await;
        Ok(())
    }

    async fn click_capture(
        cx: &mut gpui_kit::AsyncApp,
        window: &CaptureWindow,
        id: &'static str,
    ) -> Result<(), String> {
        for _ in 0..4 {
            let offset = cx
                .update_window(window.handle, |_, window, cx| {
                    window.render_frame(cx);
                    let target = window.find(id).bounds();
                    let body = window.find("settings-scroll-body").bounds();
                    body.origin.y + body.size.height / 2.
                        - target.origin.y
                        - target.size.height / 2.
                })
                .map_err(|error| format!("positioning {id} for capture: {error}"))?;
            if f32::from(offset).abs() <= 4. {
                break;
            }
            let content = window.content.clone();
            cx.update_window(window.handle, move |_, window, cx| {
                let current = content.read(cx).settings_scroll.offset().y;
                set_capture_settings_offset(&content, window, cx, current + offset);
                window.render_frame(cx);
            })
            .map_err(|error| format!("positioning {id} for capture: {error}"))?;
            wait(cx, 40).await;
        }
        cx.update_window(window.handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
            window.render_frame(cx);
        })
        .map_err(|error| format!("clicking {id}: {error}"))?;
        wait(cx, 180).await;
        Ok(())
    }

    fn set_capture_settings_offset(
        content: &gpui_kit::Entity<InventoryView>,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::App,
        target: Pixels,
    ) {
        let max = content.read(cx).settings_scroll.max_offset().y;
        let clamped = target.clamp(-max, px(0.));
        // Capture setup positions the settings page directly. Step below the
        // smooth-scroll external-step threshold so these setup moves are
        // not mistaken for user wheel input and animated.
        loop {
            let current = content.read(cx).settings_scroll.offset().y;
            if current == clamped {
                break;
            }
            let step = px(40.);
            let next = if clamped > current {
                (current + step).min(clamped)
            } else {
                (current - step).max(clamped)
            };
            content.update(cx, |view, cx| {
                view.settings_scroll.set_offset(point(px(0.), next));
                cx.notify();
            });
            window.render_frame(cx);
        }
    }

    async fn wait(cx: &gpui_kit::AsyncApp, milliseconds: u64) {
        cx.background_executor()
            .timer(Duration::from_millis(milliseconds))
            .await;
    }

    fn save_capture(
        cx: &mut gpui_kit::AsyncApp,
        window: &CaptureWindow,
        path: PathBuf,
        scale: f32,
    ) -> Result<(), String> {
        save_window_png(
            cx,
            window.handle,
            path,
            (CAPTURE_WIDTH * scale).round() as u32,
            (CAPTURE_HEIGHT * scale).round() as u32,
        )
    }

    fn save_window_png(
        cx: &mut gpui_kit::AsyncApp,
        handle: gpui_kit::AnyWindowHandle,
        path: PathBuf,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        let image = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.render_to_image()
            })
            .map_err(|error| format!("reading capture window: {error}"))?
            .map_err(|error| format!("rendering capture window: {error}"))?;
        if width > image.width() || height > image.height() {
            return Err(format!(
                "{} rendered at {}x{}, smaller than the requested {width}x{height}",
                path.display(),
                image.width(),
                image.height()
            ));
        }
        let image = if image.width() == width && image.height() == height {
            image
        } else {
            image::imageops::crop_imm(&image, 0, 0, width, height).to_image()
        };
        let first = *image.get_pixel(0, 0);
        if image.pixels().all(|pixel| *pixel == first) {
            return Err(format!("{} rendered a blank image", path.display()));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("creating {}: {error}", parent.display()))?;
        }
        image
            .save(&path)
            .map_err(|error| format!("saving {}: {error}", path.display()))?;
        eprintln!(
            "rendered {} ({}x{})",
            path.display(),
            image.width(),
            image.height()
        );
        Ok(())
    }

    struct FakeIconSource {
        icons: Vec<AppIcon>,
    }

    impl IconSource for FakeIconSource {
        fn load(&self, _apps: Arc<[InstalledApp]>) -> Vec<AppIcon> {
            self.icons.clone()
        }
    }

    fn open_view_with_icons(
        cx: &mut TestAppContext,
        source: FakeSource,
        icons: Vec<AppIcon>,
        locale: Locale,
    ) -> (
        gpui_kit::Entity<InventoryView>,
        &mut gpui_kit::VisualTestContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
        });
        cx.add_window_view(move |window, cx| {
            InventoryView::new_with_sources(
                window,
                cx,
                Arc::new(source),
                Arc::new(FakeIconSource { icons }),
                locale,
            )
        })
    }

    #[test]
    fn icon_textures_convert_rgba_to_bgra_and_reject_invalid_buffers() {
        let icon = AppIcon {
            app_id: "contoso".to_string(),
            width: 2,
            height: 1,
            rgba: vec![10, 20, 30, 255, 1, 2, 3, 4],
        };
        let texture = texture_from_icon(&icon).expect("valid icon");
        assert_eq!(texture.frame_count(), 1);
        assert_eq!(
            texture.as_bytes(0).expect("frame bytes"),
            &[30, 20, 10, 255, 3, 2, 1, 4]
        );

        let invalid = AppIcon {
            rgba: vec![0; 3],
            ..icon
        };
        assert!(texture_from_icon(&invalid).is_none());
    }

    #[gpui_kit::test]
    fn loads_icons_in_background_and_keeps_avatar_fallback(cx: &mut TestAppContext) {
        let icons = vec![
            AppIcon {
                app_id: "contoso".to_string(),
                width: 2,
                height: 2,
                rgba: [200, 100, 50, 255].repeat(4),
            },
            AppIcon {
                app_id: "fabrikam".to_string(),
                width: 2,
                height: 2,
                rgba: vec![0; 3],
            },
        ];
        let (view, cx) =
            open_view_with_icons(cx, FakeSource::ok(fixture_apps()), icons, Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| {
            assert_eq!(view.icons.len(), 1);
            assert!(view.icons.contains_key("contoso"));
            assert!(!view.icons.contains_key("fabrikam"));
            assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
            assert_eq!(view.selected_id.as_deref(), Some("contoso"));
        });
    }

    #[gpui_kit::test]
    fn loads_in_background_filters_and_clears_filters(cx: &mut TestAppContext) {
        let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::ZhCn);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        view.read_with(cx, |view, cx| {
            let table = view.table.read(cx);
            assert!(!view.loading);
            assert!(view.error.is_none());
            assert_eq!(table.delegate().rows_count(cx), 2);
            assert_eq!(table.delegate().app_id_at(0), Some("contoso"));
            assert_eq!(table.selected_row(), Some(0));
            assert_eq!(view.selected_id.as_deref(), Some("contoso"));
        });

        cx.update(|window, _| {
            let root = window.find("unis-inventory");
            assert!(root.bounds().size.width > px(0.));
            assert!(window.try_find("search-container").is_some());
            assert!(window.try_find("list-area").is_some());
            assert!(window.try_find("details-pane").is_some());
        });

        cx.simulate_input("fabrikam");
        cx.run_until_parked();
        view.read_with(cx, |view, cx| {
            assert_eq!(view.filter.query, "fabrikam");
            let table = view.table.read(cx);
            assert_eq!(table.delegate().rows_count(cx), 1);
            assert_eq!(table.delegate().app_id_at(0), Some("fabrikam"));
            assert_eq!(view.selected_id.as_deref(), Some("fabrikam"));
        });

        cx.simulate_input(" no-such-app");
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("clear-filters").is_some());
            window.click("clear-filters", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, cx| {
            assert!(view.filter.query.is_empty());
            assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
        });
    }

    #[gpui_kit::test]
    fn top_navigation_switches_software_components_and_updates(cx: &mut TestAppContext) {
        let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| {
            window.click("nav-system-components", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            assert_eq!(view.page, super::InventoryPage::SystemComponents);
            assert_eq!(view.filter.category, AppCategory::SystemComponents);
            let table = view.table.read(cx);
            assert_eq!(table.delegate().rows_count(cx), 1);
            assert_eq!(table.delegate().app_id_at(0), Some("system"));
        });

        cx.update(|window, cx| {
            window.click("nav-updates", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            assert_eq!(view.page, super::InventoryPage::Updates);
            assert_eq!(view.filter.category, AppCategory::Updates);
            let table = view.table.read(cx);
            assert_eq!(table.delegate().rows_count(cx), 1);
            assert_eq!(table.delegate().app_id_at(0), Some("update"));
        });

        cx.update(|window, cx| {
            window.click("nav-software", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            assert_eq!(view.page, super::InventoryPage::Software);
            assert_eq!(view.filter.category, AppCategory::Software);
            let table = view.table.read(cx);
            assert_eq!(table.delegate().rows_count(cx), 2);
        });
    }

    #[gpui_kit::test]
    fn top_navigation_separates_store_apps_from_desktop_software(cx: &mut TestAppContext) {
        let desktop = app("contoso", "Contoso Editor");
        let store = appx_app("Contoso.Notes", "Contoso Notes");
        let (view, cx) = open_view(cx, FakeSource::ok(vec![desktop, store]), Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        view.read_with(cx, |view, cx| {
            assert_eq!(view.page, super::InventoryPage::Software);
            let table = view.table.read(cx);
            assert_eq!(table.delegate().rows_count(cx), 1);
            assert_eq!(table.delegate().app_id_at(0), Some("contoso"));
        });
        cx.update(|window, _| {
            assert!(window.try_find("nav-software").is_some());
            assert!(window.try_find("nav-store-apps").is_some());
        });

        cx.update(|window, cx| {
            window.click("nav-store-apps", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            assert_eq!(view.page, super::InventoryPage::StoreApps);
            assert_eq!(view.filter.category, AppCategory::StoreApps);
            let table = view.table.read(cx);
            assert_eq!(table.delegate().rows_count(cx), 1);
            assert_eq!(
                table.delegate().app_id_at(0),
                Some("appx:Contoso.Notes_8wekyb3d8bbwe")
            );
            assert_eq!(
                view.selected_id.as_deref(),
                Some("appx:Contoso.Notes_8wekyb3d8bbwe")
            );
        });
        cx.update(|window, _| {
            assert!(window.try_find("manage-appx").is_some());
            assert!(window.try_find("uninstall-app").is_none());
        });

        cx.update(|window, cx| {
            window.click("nav-software", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            assert_eq!(view.page, super::InventoryPage::Software);
            let table = view.table.read(cx);
            assert_eq!(table.delegate().rows_count(cx), 1);
            assert_eq!(table.delegate().app_id_at(0), Some("contoso"));
        });
    }

    #[gpui_kit::test]
    fn clicking_a_column_header_toggles_between_descending_and_ascending(cx: &mut TestAppContext) {
        let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        settle_scroll(cx);

        view.read_with(cx, |view, cx| {
            let table = view.table.read(cx);
            assert!(!table.delegate().sort_explicit);
            assert_eq!(view.selected_id.as_deref(), Some("contoso"));
        });

        cx.update(|window, cx| {
            window.click(("app-sort-header", 3_usize), cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            let table = view.table.read(cx);
            let delegate = table.delegate();
            assert!(delegate.sort_explicit);
            assert_eq!(delegate.sort.key, AppSortKey::Size);
            assert_eq!(delegate.sort.direction, SortDirection::Descending);
            assert_eq!(delegate.app_id_at(0), Some("contoso"));
            assert_eq!(delegate.app_id_at(1), Some("fabrikam"));
            assert_eq!(delegate.selected_id.as_deref(), Some("contoso"));
            assert_eq!(table.selected_row(), delegate.row_of_id("contoso"));
        });

        cx.update(|window, cx| {
            window.click(("app-sort-header", 3_usize), cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            let table = view.table.read(cx);
            let delegate = table.delegate();
            assert_eq!(delegate.sort.key, AppSortKey::Size);
            assert_eq!(delegate.sort.direction, SortDirection::Ascending);
            assert_eq!(delegate.app_id_at(0), Some("fabrikam"));
            assert_eq!(delegate.app_id_at(1), Some("contoso"));
            assert_eq!(view.selected_id.as_deref(), Some("contoso"));
            assert_eq!(table.selected_row(), delegate.row_of_id("contoso"));
        });

        cx.update(|window, cx| {
            window.click(("app-sort-header", 3_usize), cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            let delegate = view.table.read(cx).delegate();
            assert_eq!(delegate.sort.direction, SortDirection::Descending);
        });

        cx.update(|window, cx| {
            window.click(("app-sort-header", 0_usize), cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            let delegate = view.table.read(cx).delegate();
            assert_eq!(delegate.sort.key, AppSortKey::Name);
            assert_eq!(delegate.sort.direction, SortDirection::Descending);
            assert_eq!(delegate.app_id_at(0), Some("fabrikam"));
            assert_eq!(delegate.app_id_at(1), Some("contoso"));
        });
    }

    #[gpui_kit::test]
    fn keyboard_switches_top_pages_while_search_is_focused(cx: &mut TestAppContext) {
        let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(
                view.read(cx)
                    .search
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
            );
        });

        cx.simulate_keystrokes("ctrl-tab");
        view.read_with(cx, |view, _| {
            assert_eq!(view.page, super::InventoryPage::StoreApps);
        });
        cx.simulate_keystrokes("ctrl-3");
        view.read_with(cx, |view, _| {
            assert_eq!(view.page, super::InventoryPage::SystemComponents);
        });
        cx.simulate_keystrokes("ctrl-4");
        view.read_with(cx, |view, _| {
            assert_eq!(view.page, super::InventoryPage::Updates);
        });
        cx.simulate_keystrokes("ctrl-5");
        view.read_with(cx, |view, _| {
            assert_eq!(view.page, super::InventoryPage::History);
        });
        cx.simulate_keystrokes("ctrl-6");
        view.read_with(cx, |view, _| {
            assert_eq!(view.page, super::InventoryPage::Settings);
        });
        cx.simulate_keystrokes("ctrl-shift-tab");
        view.read_with(cx, |view, _| {
            assert_eq!(view.page, super::InventoryPage::History);
        });
        cx.simulate_keystrokes("ctrl-2");
        view.read_with(cx, |view, _| {
            assert_eq!(view.page, super::InventoryPage::StoreApps);
        });
        cx.simulate_keystrokes("ctrl-1");
        view.read_with(cx, |view, _| {
            assert_eq!(view.page, super::InventoryPage::Software);
        });
    }

    #[gpui_kit::test]
    fn toggles_language_and_theme(cx: &mut TestAppContext) {
        let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::ZhCn);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| {
            window.click("language-toggle", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            assert_eq!(view.locale, Locale::En);
            assert_eq!("en", view.locale.code());
            assert_eq!(
                view.search.read(cx).presentation().placeholder().as_ref(),
                "Search name, publisher, version, or location"
            );
            assert_eq!(
                view.table.read(cx).delegate().cell_text(0, 0).as_deref(),
                Some("Contoso Editor")
            );
        });
        cx.update(|window, cx| {
            window.click("language-toggle", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| assert_eq!(view.locale, Locale::ZhCn));

        cx.update(|_, cx| assert!(!cx.theme().is_dark()));
        cx.update(|window, cx| {
            window.click("theme-toggle", cx);
            window.render_frame(cx);
        });
        cx.update(|_, cx| assert!(cx.theme().is_dark()));
        cx.update(|window, cx| {
            window.click("theme-toggle", cx);
            window.render_frame(cx);
        });
        cx.update(|_, cx| assert!(!cx.theme().is_dark()));
    }

    #[gpui_kit::test]
    fn loads_saved_settings_and_applies_them(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
            language: Some(AppLanguage::En),
            theme: ThemePreference::Dark,
            include_system_and_updates: true,
            column_widths: ColumnWidths::from_array([320, 210, 140, 100, 150]),
            ..UiSettings::default()
        }));
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::ZhCn,
            backend.clone(),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|_, cx| assert!(cx.theme().is_dark()));
        view.read_with(cx, |view, cx| {
            assert_eq!(view.locale, Locale::En);
            assert_eq!(view.settings.language, Some(AppLanguage::En));
            assert_eq!(view.settings.theme, ThemePreference::Dark);
            assert_eq!(view.filter.category, AppCategory::Software);
            assert!(
                view.settings.include_system_and_updates,
                "legacy preference stays readable without changing the default page"
            );
            let table = view.table.read(cx);
            assert_eq!(table.delegate().rows_count(cx), 2);
            assert_eq!(table.col_width(0), Some(px(320.)));
            assert_eq!(table.col_width(1), Some(px(210.)));
            assert_eq!(table.col_width(4), Some(px(150.)));
            assert_eq!(
                view.search.read(cx).presentation().placeholder().as_ref(),
                "Search name, publisher, version, or location"
            );
        });
        assert!(
            backend.saved().is_empty(),
            "loading settings must not rewrite the file"
        );
    }

    #[gpui_kit::test]
    fn settings_page_updates_persists_and_resets_preferences(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::ZhCn,
            backend.clone(),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert_eq!(view.page, super::InventoryPage::Settings);
            assert!(view.modal.is_none());
        });
        cx.update(|window, _| {
            for id in [
                "settings-cat-general",
                "settings-cat-appearance",
                "settings-cat-uninstall",
                "settings-cat-safety",
                "settings-cat-updates",
                "settings-cat-about",
                "settings-language-zh",
                "settings-language-en",
                "settings-reset-columns",
                "settings-reset",
                "settings-reset-appearance",
            ] {
                assert!(window.try_find(id).is_some(), "{id} is missing");
            }
            assert!(
                window
                    .try_find("settings-show-system-and-updates")
                    .is_none()
            );
            assert!(window.try_find("settings-done").is_none());
            assert!(window.try_find("settings-page").is_some());
        });

        cx.update(|window, cx| {
            window.click("settings-language-en", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| assert_eq!(view.locale, Locale::En));
        assert_eq!(
            backend.last_saved().and_then(|settings| settings.language),
            Some(AppLanguage::En)
        );

        cx.update(|window, cx| {
            window.click("settings-cat-appearance", cx);
            window.render_frame(cx);
            for id in [
                "settings-theme-system",
                "settings-theme-light",
                "settings-theme-dark",
            ] {
                assert!(window.try_find(id).is_some(), "{id} is missing");
            }
            window.click("settings-theme-dark", cx);
            window.render_frame(cx);
            window.click("settings-cat-general", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert!(cx.theme().is_dark()));
        assert_eq!(
            backend.last_saved().map(|settings| settings.theme),
            Some(ThemePreference::Dark)
        );

        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.apply_column_widths(&[px(340.), px(220.), px(120.), px(100.), px(130.)], cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(
            backend
                .last_saved()
                .map(|settings| settings.column_widths.to_array()),
            Some([340, 220, 120, 100, 130])
        );
        cx.update(|window, cx| {
            window.scroll(
                "settings-scroll-body",
                ScrollDelta::Pixels(point(px(0.), px(-5_000.))),
                cx,
            );
            window.render_frame(cx);
        });
        settle_scroll(cx);
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("settings-reset-columns", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            backend.last_saved().map(|settings| settings.column_widths),
            Some(ColumnWidths::default())
        );
        view.read_with(cx, |view, cx| {
            assert_eq!(view.table.read(cx).col_width(0), Some(px(260.)));
        });

        cx.update(|window, cx| {
            window.click("settings-reset", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert!(!cx.theme().is_dark()));
        view.read_with(cx, |view, cx| {
            assert_eq!(view.locale, Locale::ZhCn);
            assert_eq!(view.settings, UiSettings::default());
            assert_eq!(view.filter.category, AppCategory::Software);
            assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
            assert_eq!(view.page, super::InventoryPage::Settings);
            assert!(view.modal.is_none());
            assert!(view.settings_error.is_none());
        });
        assert_eq!(backend.resets(), 1);

        cx.update(|window, cx| {
            window.click("nav-software", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            assert_eq!(view.page, super::InventoryPage::Software);
            assert_eq!(view.filter.category, AppCategory::Software);
            assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
            assert!(view.modal.is_none());
        });
    }

    #[gpui_kit::test]
    fn title_bar_toggles_are_saved(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let (_view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::ZhCn,
            backend.clone(),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| {
            window.click("language-toggle", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            backend.last_saved().and_then(|settings| settings.language),
            Some(AppLanguage::En)
        );

        cx.update(|window, cx| {
            window.click("theme-toggle", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            backend.last_saved().map(|settings| settings.theme),
            Some(ThemePreference::Dark)
        );
    }

    #[gpui_kit::test]
    fn column_widths_are_clamped_and_persisted(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend.clone(),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.apply_column_widths(&[px(9_999.), px(-5.), px(120.), px(100.), px(130.)], cx);
            });
        });
        cx.run_until_parked();
        let saved = backend.last_saved().expect("widths saved");
        assert_eq!(saved.column_widths.to_array(), [600, 100, 120, 100, 130]);
        view.read_with(cx, |view, cx| {
            assert_eq!(
                view.settings.column_widths.to_array(),
                [600, 100, 120, 100, 130]
            );
            let table = view.table.read(cx);
            assert_eq!(table.col_width(0), Some(px(600.)));
            assert_eq!(table.col_width(1), Some(px(100.)));
        });

        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.apply_column_widths(&[px(300.), px(200.), px(120.), px(100.), px(130.)], cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(
            backend
                .last_saved()
                .map(|settings| settings.column_widths.to_array()),
            Some([300, 200, 120, 100, 130])
        );
    }

    #[gpui_kit::test]
    fn settings_errors_fall_back_without_blocking_the_interface(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::failing_load("settings unreadable"));
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend.clone(),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| {
            assert_eq!(view.locale, Locale::En);
            assert!(view.settings_error.is_some());
            assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
        });
        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
        });
        cx.update(|window, _| assert!(window.try_find("settings-error").is_some()));
        cx.update(|window, cx| {
            window.click("nav-software", cx);
            window.render_frame(cx);
        });

        backend.set_save_error(Some("access denied"));
        cx.update(|window, cx| {
            window.click("theme-toggle", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|_, cx| assert!(cx.theme().is_dark()));
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings.theme, ThemePreference::Dark);
            assert!(view.settings_error.is_some());
        });
        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
        });
        cx.update(|window, _| assert!(window.try_find("settings-error").is_some()));

        backend.set_save_error(None);
        cx.update(|window, cx| {
            window.click("settings-cat-appearance", cx);
            window.render_frame(cx);
            window.click("settings-theme-light", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| {
            assert_eq!(view.settings.theme, ThemePreference::Light);
            assert!(view.settings_error.is_none());
            assert_eq!(view.page, super::InventoryPage::Settings);
            assert!(view.modal.is_none());
            assert!(view.table.read(cx).delegate().rows_count(cx) == 2);
        });
    }

    #[gpui_kit::test]
    fn leaving_settings_returns_to_the_software_list(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert_eq!(view.page, super::InventoryPage::Settings);
            assert!(view.modal.is_none());
        });
        cx.update(|window, cx| {
            window.click("nav-software", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            assert_eq!(view.page, super::InventoryPage::Software);
            assert_eq!(view.filter.category, AppCategory::Software);
            assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
            assert!(view.modal.is_none());
        });
    }

    #[gpui_kit::test]
    fn settings_page_fits_at_supported_scales(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
        });
        cx.executor().advance_clock(Duration::from_millis(250));
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        });
        let handle = cx.windows()[0];
        for (locale_id, expected_locale) in [
            ("settings-language-en", Locale::En),
            ("settings-language-zh", Locale::ZhCn),
        ] {
            cx.simulate_window_scale_factor_change(handle, 1.0);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.click(locale_id, cx);
                window.render_frame(cx);
            });
            cx.run_until_parked();
            view.read_with(cx, |view, _| assert_eq!(view.locale, expected_locale));

            for scale in [1.0_f32, 1.25, 1.5, 2.0] {
                cx.simulate_window_scale_factor_change(handle, scale);
                cx.simulate_window_resize(handle, size(px(900.), px(560.)));
                cx.update(|window, cx| {
                    window.render_frame(cx);
                    let page = window.find("settings-page").bounds();
                    assert!(page.origin.x >= px(0.) && page.origin.y >= px(0.));
                    assert!(page.origin.x + page.size.width <= px(901.));
                    assert!(page.origin.y + page.size.height <= px(561.));
                    for id in [
                        "settings-cat-general",
                        "settings-cat-appearance",
                        "settings-language-en",
                        "settings-language-zh",
                        "settings-reset",
                        "settings-reset-appearance",
                    ] {
                        let control = window.find(id).bounds();
                        assert!(control.size.width > px(0.), "{id} visible at {scale}");
                        assert!(
                            control.origin.x + control.size.width <= px(901.),
                            "{id} inside width at {scale}"
                        );
                        assert!(
                            control.origin.y + control.size.height <= px(561.),
                            "{id} inside height at {scale}"
                        );
                    }
                    window.click("settings-cat-appearance", cx);
                    window.render_frame(cx);
                    let theme_control = window.find("settings-theme-system").bounds();
                    assert!(
                        theme_control.size.width > px(0.),
                        "settings-theme-system visible at {scale}"
                    );
                    assert!(
                        theme_control.origin.x + theme_control.size.width <= px(901.),
                        "settings-theme-system inside width at {scale}"
                    );
                    assert!(
                        theme_control.origin.y + theme_control.size.height <= px(561.),
                        "settings-theme-system inside height at {scale}"
                    );
                    window.click("settings-cat-general", cx);
                    window.render_frame(cx);
                });
            }
        }
        view.read_with(cx, |view, _| {
            assert_eq!(view.page, super::InventoryPage::Settings);
        });
    }

    #[gpui_kit::test]
    fn short_settings_page_scrolls_to_reach_the_column_reset(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
            column_widths: ColumnWidths::from_array([320, 210, 140, 100, 150]),
            ..UiSettings::default()
        }));
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend.clone(),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let handle = cx.windows()[0];
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| {
            let body = window.find("settings-scroll-body").bounds();
            let reset = window.find("settings-reset-columns").bounds();
            assert!(
                reset.origin.y + reset.size.height > body.origin.y + body.size.height,
                "the column reset starts below the folded settings body: {reset:?} vs {body:?}"
            );
            window.scroll(
                "settings-scroll-body",
                ScrollDelta::Pixels(point(px(0.), px(-5_000.))),
                cx,
            );
            window.render_frame(cx);
        });
        settle_scroll(cx);
        cx.update(|window, cx| {
            let body = window.find("settings-scroll-body").bounds();
            let reset = window.find("settings-reset-columns").bounds();
            assert!(
                reset.origin.y + reset.size.height <= body.origin.y + body.size.height,
                "scrolling reveals the column reset: {reset:?} vs {body:?}"
            );
            window.click("settings-reset-columns", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            backend.last_saved().map(|settings| settings.column_widths),
            Some(ColumnWidths::default())
        );
        cx.update(|window, cx| {
            window.click("nav-software", cx);
            window.render_frame(cx);
        });
        let list_width = cx.update(|window, _| window.find("list-area").bounds().size.width);
        view.read_with(cx, |view, cx| {
            assert_eq!(view.settings.column_widths, ColumnWidths::default());
            let fitted = super::fit_column_widths(ColumnWidths::default(), f32::from(list_width));
            assert_eq!(
                view.table.read(cx).col_width(0),
                Some(px(f32::from(fitted.name)))
            );
            assert!(fitted.name < unis_core::NAME_COLUMN_DEFAULT_WIDTH);
        });
    }

    #[gpui_kit::test]
    fn appearance_settings_apply_persist_and_reset_only_appearance(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let system = SystemAppearance::default();
        let appearance = SharedAppearanceSource::new(system);
        let (view, cx) = open_view_with_appearance(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::ZhCn,
            backend.clone(),
            appearance,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        tall_settings_window(cx);
        open_settings_panel(cx);
        cx.simulate_accessibility_activation();

        cx.update(|window, _| {
            for id in [
                "settings-theme-system",
                "settings-theme-light",
                "settings-theme-dark",
                "settings-base-neutral",
                "settings-base-cool",
                "settings-base-warm",
                "settings-base-sage",
                "settings-base-custom",
                "settings-accent-system",
                "settings-accent-blue",
                "settings-accent-teal",
                "settings-accent-violet",
                "settings-accent-amber",
                "settings-accent-rose",
                "settings-accent-custom",
                "settings-material-system",
                "settings-material-solid",
                "settings-material-mica",
                "settings-motion-system",
                "settings-motion-full",
                "settings-motion-reduced",
                "settings-motion-off",
                "settings-reset-appearance",
                "settings-reset",
            ] {
                assert!(window.try_find(id).is_some(), "{id} is missing");
            }
        });

        // Unrelated preferences are set first, so the appearance assertions
        // below prove that appearance saves never overwrite them.
        cx.update(|window, cx| {
            window.click("settings-cat-general", cx);
            window.render_frame(cx);
            window.click("settings-language-en", cx);
            window.render_frame(cx);
            window.click("settings-cat-appearance", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.apply_column_widths(&[px(340.), px(220.), px(120.), px(100.), px(130.)], cx);
            });
        });
        cx.run_until_parked();

        cx.update(|window, cx| {
            window.click("settings-theme-dark", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert!(cx.theme().is_dark()));
        let themed = view.read_with(cx, |view, _| view.settings.appearance());
        assert_eq!(themed.theme, ThemePreference::Dark);
        assert_eq!(
            view.read_with(cx, |view, _| view.resolved_appearance.palette),
            themed.resolve(&system).palette
        );
        assert_eq!(
            backend.last_saved().map(|settings| settings.theme),
            Some(ThemePreference::Dark)
        );

        cx.update(|window, cx| {
            window.click("settings-base-warm", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings.base_palette, BasePalettePreference::Warm);
            assert_eq!(
                view.resolved_appearance.palette.background,
                AppearanceSettings {
                    theme: ThemePreference::Dark,
                    base_palette: BasePalettePreference::Warm,
                    ..AppearanceSettings::default()
                }
                .resolve(&system)
                .palette
                .background
            );
        });
        assert_eq!(
            backend.last_saved().map(|settings| settings.base_palette),
            Some(BasePalettePreference::Warm)
        );

        let before_accent = view.read_with(cx, |view, _| view.resolved_appearance.palette);
        cx.update(|window, cx| {
            window.click("settings-accent-violet", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(
                view.settings.accent,
                AccentPreference::Preset(AccentPreset::Violet)
            );
            assert_ne!(
                view.resolved_appearance.palette.accent,
                before_accent.accent
            );
            assert_eq!(
                view.resolved_appearance.palette.danger,
                before_accent.danger
            );
            assert_eq!(
                view.resolved_appearance.palette.danger_foreground,
                before_accent.danger_foreground
            );
            assert_eq!(
                view.resolved_appearance.palette.warning,
                before_accent.warning
            );
            assert_eq!(
                view.resolved_appearance.palette.success,
                before_accent.success
            );
        });
        assert_eq!(
            backend.last_saved().map(|settings| settings.accent),
            Some(AccentPreference::Preset(AccentPreset::Violet))
        );

        cx.update(|window, cx| {
            window.click("settings-cat-appearance", cx);
            window.render_frame(cx);
            window.click("settings-motion-off", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings.motion, MotionPreference::Off);
            assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Off);
            assert!(view.resolved_appearance.material == EffectiveWindowMaterial::Solid);
        });
        cx.update(|_, cx| {
            let motion = &cx.theme().motion;
            assert_eq!(motion.duration_fast, Duration::ZERO);
            assert_eq!(motion.duration_normal, Duration::ZERO);
            assert_eq!(motion.duration_slow, Duration::ZERO);
            assert_eq!(motion.distance_short, rems(0.));
            assert_eq!(motion.distance_medium, rems(0.));
            assert!(
                cx.reduce_motion(),
                "off also stops framework indicators and transitions"
            );
        });

        cx.update(|window, cx| {
            window.click("settings-material-solid", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings.material, WindowMaterialPreference::Solid);
            assert_eq!(
                view.resolved_appearance.material,
                EffectiveWindowMaterial::Solid
            );
        });

        let saved = backend.last_saved().expect("appearance saved");
        assert_eq!(saved.language, Some(AppLanguage::En));
        assert_eq!(saved.column_widths.to_array(), [340, 220, 120, 100, 130]);
        assert_eq!(saved.theme, ThemePreference::Dark);
        assert_eq!(saved.base_palette, BasePalettePreference::Warm);
        assert_eq!(saved.accent, AccentPreference::Preset(AccentPreset::Violet));
        assert_eq!(saved.material, WindowMaterialPreference::Solid);
        assert_eq!(saved.motion, MotionPreference::Off);

        cx.update(|window, cx| {
            window.click("settings-reset-appearance", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings.appearance(), AppearanceSettings::default());
            assert_eq!(view.resolved_appearance.theme, ResolvedTheme::Light);
            assert_eq!(view.locale, Locale::En);
            assert_eq!(view.filter.category, AppCategory::Software);
            assert_eq!(
                view.settings.column_widths.to_array(),
                [340, 220, 120, 100, 130]
            );
        });
        cx.update(|_, cx| assert!(!cx.theme().is_dark()));
        let saved = backend.last_saved().expect("appearance reset saved");
        assert_eq!(saved.appearance(), AppearanceSettings::default());
        assert_eq!(saved.language, Some(AppLanguage::En));
        assert_eq!(saved.column_widths.to_array(), [340, 220, 120, 100, 130]);
        assert_eq!(
            backend.resets(),
            0,
            "resetting appearance must not delete the settings file"
        );

        // Full reset still clears everything, including the unrelated
        // preferences preserved by the appearance-only reset.
        cx.update(|window, cx| {
            window.click("settings-reset", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings, UiSettings::default());
            assert_eq!(view.filter.category, AppCategory::Software);
            assert_eq!(view.settings.column_widths, ColumnWidths::default());
        });
        assert_eq!(backend.resets(), 1);
    }

    #[gpui_kit::test]
    fn appearance_follows_windows_changes_and_high_contrast_overrides(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let source = SharedAppearanceSource::new(supported_mica_system());
        let (view, cx) = open_view_with_appearance(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend.clone(),
            source.clone(),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| {
            assert_eq!(view.resolved_appearance.theme, ResolvedTheme::Light);
            assert_eq!(
                view.resolved_appearance.material,
                EffectiveWindowMaterial::Mica
            );
            assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Full);
            assert_eq!(
                view.resolved_appearance.requested_accent,
                ColorHex::from_rgb(0x00, 0x67, 0xC0)
            );
            let tokens = theme::tokens(cx);
            assert_eq!(tokens.chrome.a, 0.);
            assert_eq!(
                theme::root_background(&view.resolved_appearance, &tokens).a,
                0.
            );
        });
        cx.update(|_, cx| assert_eq!(cx.theme().title_bar.a, 0.));

        // Windows switches to dark, drops animations, and turns transparency
        // off while the user follows system for every appearance group.
        source.set(SystemAppearance {
            theme: SystemTheme::Dark,
            accent: ColorHex::from_rgb(0xB4, 0x2B, 0x61),
            transparency_enabled: false,
            animations_enabled: false,
            ..supported_mica_system()
        });
        pump_appearance(cx);
        view.read_with(cx, |view, cx| {
            assert_eq!(
                view.settings.appearance(),
                AppearanceSettings::default(),
                "following Windows never rewrites the stored choices"
            );
            assert_eq!(view.resolved_appearance.theme, ResolvedTheme::Dark);
            assert_eq!(
                view.resolved_appearance.requested_accent,
                ColorHex::from_rgb(0xB4, 0x2B, 0x61)
            );
            assert_eq!(
                view.resolved_appearance.material,
                EffectiveWindowMaterial::Solid
            );
            assert_eq!(
                view.resolved_appearance.material_fallback,
                Some(MaterialUnavailableReason::TransparencyDisabled)
            );
            assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Off);
            let tokens = theme::tokens(cx);
            assert_eq!(tokens.chrome.a, 1.);
            assert_eq!(
                theme::root_background(&view.resolved_appearance, &tokens).a,
                1.
            );
        });
        cx.update(|_, cx| {
            assert!(cx.theme().is_dark());
            assert_eq!(cx.theme().title_bar.a, 1.);
            assert_eq!(cx.theme().motion.duration_normal, Duration::ZERO);
            assert_eq!(cx.theme().motion.distance_short, rems(0.));
            assert!(cx.reduce_motion());
        });

        // High contrast takes over colors and material even when the user
        // selected specific values, and the options are disabled with a
        // screen-reader reason instead of silently doing nothing.
        let contrast = SystemHighContrastColors::default();
        source.set(SystemAppearance {
            high_contrast: Some(contrast),
            ..supported_mica_system()
        });
        pump_appearance(cx);
        view.read_with(cx, |view, _| {
            assert!(view.resolved_appearance.high_contrast);
            assert_eq!(
                view.resolved_appearance.palette.background,
                contrast.background
            );
            assert_eq!(view.resolved_appearance.palette.text, contrast.text);
            assert_eq!(view.resolved_appearance.palette.accent, contrast.highlight);
            assert_eq!(
                view.resolved_appearance.material,
                EffectiveWindowMaterial::Solid
            );
            assert_eq!(
                view.resolved_appearance.material_fallback,
                Some(MaterialUnavailableReason::HighContrast)
            );
        });
        tall_settings_window(cx);
        open_settings_panel(cx);
        cx.simulate_accessibility_activation();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            let theme_dark = window.find("settings-theme-dark");
            assert_eq!(theme_dark.disabled(), Some(true));
            assert!(
                theme_dark
                    .label()
                    .unwrap_or_default()
                    .contains("high contrast"),
                "{:?}",
                theme_dark.label()
            );
            let base_custom = window.find("settings-base-custom");
            assert_eq!(base_custom.disabled(), Some(true));
            assert!(
                base_custom
                    .label()
                    .unwrap_or_default()
                    .contains("high contrast")
            );
            let accent_rose = window.find("settings-accent-rose");
            assert_eq!(accent_rose.disabled(), Some(true));
            assert!(
                accent_rose
                    .label()
                    .unwrap_or_default()
                    .contains("high contrast")
            );
            let mica = window.find("settings-material-mica");
            assert_eq!(mica.disabled(), Some(true));
            assert!(mica.label().unwrap_or_default().contains("high contrast"));
            assert_ne!(
                window.find("settings-motion-off").disabled(),
                Some(true),
                "motion stays independent from the high-contrast override"
            );
            let tree = window.debug_a11y_tree_json().unwrap_or_default();
            assert!(tree.contains("high contrast"));
        });
        cx.update(|window, cx| {
            window.click("settings-theme-dark", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings.theme, ThemePreference::System);
            assert!(view.resolved_appearance.high_contrast);
            assert_eq!(
                view.resolved_appearance.palette.background,
                contrast.background
            );
        });

        // Motion is still a user choice under high contrast and is saved.
        cx.update(|window, cx| {
            window.click("settings-cat-appearance", cx);
            window.render_frame(cx);
            window.click("settings-motion-off", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            backend.last_saved().map(|settings| settings.motion),
            Some(MotionPreference::Off)
        );
        view.read_with(cx, |view, _| {
            assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Off);
            assert!(view.resolved_appearance.high_contrast);
        });

        // Turning high contrast off restores the followed system appearance
        // while keeping the explicit motion choice.
        source.set(supported_mica_system());
        pump_appearance(cx);
        view.read_with(cx, |view, cx| {
            assert!(!view.resolved_appearance.high_contrast);
            assert_eq!(view.resolved_appearance.theme, ResolvedTheme::Light);
            assert_eq!(
                view.resolved_appearance.material,
                EffectiveWindowMaterial::Mica
            );
            assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Off);
            assert_eq!(theme::tokens(cx).chrome.a, 0.);
        });
    }

    #[gpui_kit::test]
    fn loads_saved_appearance_and_explicit_choices_override_system(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
            language: Some(AppLanguage::En),
            theme: ThemePreference::Light,
            base_palette: BasePalettePreference::Sage,
            accent: AccentPreference::Preset(AccentPreset::Teal),
            material: WindowMaterialPreference::Solid,
            motion: MotionPreference::Full,
            ..UiSettings::default()
        }));
        let system = SystemAppearance {
            theme: SystemTheme::Dark,
            accent: ColorHex::from_rgb(0xB4, 0x2B, 0x61),
            transparency_enabled: true,
            animations_enabled: false,
            ..supported_mica_system()
        };
        let (view, cx) = open_view_with_appearance(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::ZhCn,
            backend.clone(),
            SharedAppearanceSource::new(system),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|_, cx| assert!(!cx.theme().is_dark()));
        view.read_with(cx, |view, _| {
            assert_eq!(view.locale, Locale::En);
            assert_eq!(
                view.settings.appearance(),
                AppearanceSettings {
                    theme: ThemePreference::Light,
                    base_palette: BasePalettePreference::Sage,
                    accent: AccentPreference::Preset(AccentPreset::Teal),
                    material: WindowMaterialPreference::Solid,
                    motion: MotionPreference::Full,
                }
            );
            let expected = view.settings.appearance().resolve(&system);
            assert_eq!(view.resolved_appearance.palette, expected.palette);
            assert_eq!(view.resolved_appearance.theme, ResolvedTheme::Light);
            assert_eq!(
                view.resolved_appearance.material,
                EffectiveWindowMaterial::Solid
            );
            assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Full);
            assert_eq!(
                view.resolved_appearance.requested_accent,
                AccentPreset::Teal.seed()
            );
        });
        cx.update(|_, cx| {
            assert!(cx.theme().motion.duration_normal > Duration::ZERO);
            assert!(cx.theme().motion.distance_short.0 > 0.);
            assert!(
                !cx.reduce_motion(),
                "an explicit Full choice overrides Windows animations being off"
            );
        });
        assert!(
            backend.saved().is_empty(),
            "loading saved appearance must not rewrite the file"
        );
    }

    #[gpui_kit::test]
    fn mica_is_disabled_with_a_reason_until_real_support_exists(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let source = SharedAppearanceSource::new(SystemAppearance::default());
        let (view, cx) = open_view_with_appearance(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend.clone(),
            source.clone(),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| {
            assert_eq!(
                mica_unavailable_reason(&view.system_appearance),
                Some(MaterialUnavailableReason::UnsupportedWindowsVersion)
            );
            assert!(!view.resolved_appearance.mica_available);
            assert_eq!(
                view.resolved_appearance.material,
                EffectiveWindowMaterial::Solid
            );
            assert_eq!(
                view.resolved_appearance.material_fallback,
                Some(MaterialUnavailableReason::UnsupportedWindowsVersion)
            );
            let tokens = theme::tokens(cx);
            assert_eq!(tokens.chrome.a, 1.);
            assert_eq!(
                theme::root_background(&view.resolved_appearance, &tokens).a,
                1.
            );
        });
        cx.update(|_, cx| assert_eq!(cx.theme().title_bar.a, 1.));
        tall_settings_window(cx);
        open_settings_panel(cx);
        cx.update(|window, _| {
            let mica = window.find("settings-material-mica");
            assert_eq!(mica.disabled(), Some(true));
            assert!(
                mica.label().unwrap_or_default().contains("Windows version"),
                "{:?}",
                mica.label()
            );
            assert_ne!(
                window.find("settings-material-solid").disabled(),
                Some(true)
            );
        });
        cx.update(|window, cx| {
            window.click("settings-material-mica", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings.material, WindowMaterialPreference::System);
            assert_eq!(
                view.resolved_appearance.material,
                EffectiveWindowMaterial::Solid
            );
        });
        assert!(
            backend.saved().is_empty(),
            "a disabled material option must not change or save settings"
        );

        // Windows 11 22H2 with transparency enabled can render real Mica.
        source.set(supported_mica_system());
        pump_appearance(cx);
        view.read_with(cx, |view, cx| {
            assert!(view.resolved_appearance.mica_available);
            assert_eq!(
                view.resolved_appearance.material,
                EffectiveWindowMaterial::Mica
            );
            assert_eq!(view.resolved_appearance.material_fallback, None);
            assert_eq!(view.settings.material, WindowMaterialPreference::System);
            let tokens = theme::tokens(cx);
            assert_eq!(tokens.chrome.a, 0.);
            assert_eq!(
                theme::root_background(&view.resolved_appearance, &tokens).a,
                0.
            );
        });
        cx.update(|_, cx| assert_eq!(cx.theme().title_bar.a, 0.));
        cx.update(|window, _| {
            assert_ne!(window.find("settings-material-mica").disabled(), Some(true));
        });
        cx.update(|window, cx| {
            window.click("settings-material-mica", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            backend.last_saved().map(|settings| settings.material),
            Some(WindowMaterialPreference::Mica)
        );

        // Turning Windows transparency off falls back to a clear solid window
        // without discarding the saved Mica preference.
        source.set(SystemAppearance {
            transparency_enabled: false,
            ..supported_mica_system()
        });
        pump_appearance(cx);
        view.read_with(cx, |view, cx| {
            assert_eq!(view.settings.material, WindowMaterialPreference::Mica);
            assert_eq!(
                view.resolved_appearance.material,
                EffectiveWindowMaterial::Solid
            );
            assert_eq!(
                view.resolved_appearance.material_fallback,
                Some(MaterialUnavailableReason::TransparencyDisabled)
            );
            assert_eq!(
                theme::root_background(&view.resolved_appearance, &theme::tokens(cx)).a,
                1.
            );
        });
        cx.update(|window, _| {
            let mica = window.find("settings-material-mica");
            assert_eq!(mica.disabled(), Some(true));
            assert!(
                mica.label().unwrap_or_default().contains("transparency"),
                "{:?}",
                mica.label()
            );
            let current = window.find("settings-material-current");
            assert_eq!(
                current.label(),
                Some(
                    "Current: clear solid window. Windows transparency effects are off; using solid instead."
                )
            );
        });

        // Choosing solid explicitly is not a fallback, so its current value
        // must not repeat the unavailable Mica explanation.
        cx.update(|window, cx| {
            window.click("settings-material-solid", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings.material, WindowMaterialPreference::Solid);
            assert_eq!(
                view.resolved_appearance.material,
                EffectiveWindowMaterial::Solid
            );
            assert_eq!(view.resolved_appearance.material_fallback, None);
        });
        cx.update(|window, _| {
            let current = window.find("settings-material-current");
            assert_eq!(current.label(), Some("Current: clear solid window."));
        });

        source.set(supported_mica_system());
        pump_appearance(cx);
        cx.update(|window, cx| {
            window.click("settings-material-mica", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings.material, WindowMaterialPreference::Mica);
            assert_eq!(
                view.resolved_appearance.material,
                EffectiveWindowMaterial::Mica
            );
        });
    }

    #[gpui_kit::test]
    fn motion_levels_change_new_transitions_and_keep_static_state(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let source = SharedAppearanceSource::new(supported_mica_system());
        let (view, cx) = open_view_with_appearance(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend.clone(),
            source.clone(),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        tall_settings_window(cx);
        open_settings_panel(cx);
        cx.simulate_accessibility_activation();

        view.read_with(cx, |view, _| {
            assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Full);
        });
        cx.update(|_, cx| {
            let motion = &cx.theme().motion;
            assert!(motion.duration_fast > Duration::ZERO);
            assert!(motion.duration_normal > Duration::ZERO);
            assert!(motion.duration_slow > Duration::ZERO);
            assert!(motion.distance_short.0 > 0.);
            assert!(motion.distance_medium.0 > 0.);
        });
        let full = theme::motion_spec(EffectiveMotion::Full);
        let reduced = theme::motion_spec(EffectiveMotion::Reduced);
        let off = theme::motion_spec(EffectiveMotion::Off);
        assert!(full.modal_fade > reduced.modal_fade);
        assert!((full.modal_scale - 0.96).abs() < f32::EPSILON);
        assert!(full.modal_offset > px(0.));
        assert!(full.page_fade > Duration::ZERO);
        assert!(full.page_offset > px(0.));
        assert!(full.row_fade > Duration::ZERO);
        assert!(full.row_offset > px(0.));
        assert!(reduced.modal_fade > Duration::ZERO);
        assert!(reduced.page_fade > Duration::ZERO);
        assert_eq!(reduced.modal_offset, px(0.));
        assert_eq!(reduced.modal_scale, 1.0);
        assert_eq!(reduced.page_offset, px(0.));
        assert_eq!(reduced.row_offset, px(0.));
        assert!(reduced.row_fade > Duration::ZERO);
        assert_eq!(off.modal_fade, Duration::ZERO);
        assert_eq!(off.page_fade, Duration::ZERO);
        assert_eq!(off.page_offset, px(0.));
        assert_eq!(off.row_fade, Duration::ZERO);
        assert_eq!(off.row_settle, Duration::ZERO);

        cx.update(|window, cx| {
            window.click("settings-motion-reduced", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings.motion, MotionPreference::Reduced);
            assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Reduced);
        });
        cx.update(|_, cx| {
            let motion = &cx.theme().motion;
            assert!(motion.duration_normal > Duration::ZERO);
            assert_eq!(motion.distance_short, rems(0.));
            assert_eq!(motion.distance_medium, rems(0.));
            assert!(cx.reduce_motion());
        });

        cx.update(|window, cx| {
            window.click("settings-cat-appearance", cx);
            window.render_frame(cx);
            window.click("settings-motion-off", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings.motion, MotionPreference::Off);
            assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Off);
        });
        cx.update(|_, cx| {
            let motion = &cx.theme().motion;
            assert_eq!(motion.duration_fast, Duration::ZERO);
            assert_eq!(motion.duration_normal, Duration::ZERO);
            assert_eq!(motion.duration_slow, Duration::ZERO);
            assert_eq!(motion.distance_short, rems(0.));
            assert_eq!(motion.distance_medium, rems(0.));
            assert!(cx.reduce_motion());
        });

        // With motion off the settings content is still fully readable and
        // operable; motion never carries state on its own.
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("settings-motion-off").is_some());
            assert!(window.try_find("settings-page").is_some());
        });

        // Follow Windows: disabling client-area animations maps to off,
        // re-enabling maps back to full, without rewriting the preference.
        cx.update(|window, cx| {
            window.click("settings-motion-system", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        source.set(SystemAppearance {
            animations_enabled: false,
            ..supported_mica_system()
        });
        pump_appearance(cx);
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings.motion, MotionPreference::System);
            assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Off);
        });
        source.set(supported_mica_system());
        pump_appearance(cx);
        view.read_with(cx, |view, _| {
            assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Full);
            assert_eq!(view.settings.motion, MotionPreference::System);
        });
        cx.update(|_, cx| {
            assert!(
                !cx.reduce_motion(),
                "re-enabling Windows animations restores full motion"
            );
        });
    }

    #[gpui_kit::test]
    fn page_transition_honors_each_motion_level_without_spinning(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
            motion: MotionPreference::Full,
            ..UiSettings::default()
        }));
        let appearance = SharedAppearanceSource::new(supported_mica_system());
        let (view, cx) = open_view_with_appearance(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend,
            appearance,
        );
        cx.run_until_parked();
        tall_settings_window(cx);
        settle_scroll(cx);

        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
        });
        let (started_at, level) = view.read_with(cx, |view, _| {
            let motion = view.page_motion.expect("page transition state");
            (motion.started_at, view.resolved_appearance.motion)
        });
        let initial_motion = theme::motion_spec(level);
        assert_eq!(level, EffectiveMotion::Full);
        assert_eq!(initial_motion.page_offset, px(10.));
        let initial_x = cx.update(|window, _| window.find("settings-page").bounds().origin.x);
        assert!(
            (initial_x - initial_motion.page_offset).abs() <= px(1.),
            "the new page starts offset: {initial_x:?}"
        );

        cx.executor().advance_clock(Duration::from_millis(70));
        cx.update(|window, cx| {
            assert!(window.simulate_next_frame(cx) > 0);
            window.render_frame(cx);
        });
        let middle_x = cx.update(|window, _| window.find("settings-page").bounds().origin.x);
        assert!(middle_x > px(0.) && middle_x < initial_x);

        cx.executor().advance_clock(Duration::from_millis(120));
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        });
        cx.update(|window, cx| {
            assert_eq!(window.find("settings-page").bounds().origin.x, px(0.));
            assert_eq!(
                window.simulate_next_frame(cx),
                0,
                "a settled page must not keep requesting frames"
            );
        });
        view.read_with(cx, |view, _| assert!(view.page_motion.is_none()));

        // Leaving and re-entering starts a fresh entrance.
        cx.update(|window, cx| {
            window.click("nav-software", cx);
            window.render_frame(cx);
        });
        cx.executor().advance_clock(Duration::from_millis(20));
        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
        });
        let reopened_at = view.read_with(cx, |view, _| {
            view.page_motion
                .expect("reopened page transition")
                .started_at
        });
        assert!(
            reopened_at > started_at,
            "reopening starts a fresh entrance"
        );
        cx.executor().advance_clock(Duration::from_millis(250));
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| assert!(view.page_motion.is_none()));

        cx.update(|window, cx| {
            window.click("settings-cat-appearance", cx);
            window.render_frame(cx);
            window.click("settings-motion-off", cx);
            window.render_frame(cx);
        });
        cx.update(|window, cx| {
            window.click("nav-software", cx);
            window.render_frame(cx);
            window.click("nav-settings", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| assert!(view.page_motion.is_none()));
        cx.update(|window, cx| {
            assert_eq!(window.find("settings-page").bounds().origin.x, px(0.));
            assert!(
                window.simulate_next_frame(cx) > 0,
                "the tab list settles its tab stop on the next frame"
            );
            window.render_frame(cx);
        });
        cx.update(|window, cx| {
            assert_eq!(
                window.simulate_next_frame(cx),
                0,
                "with motion off the settled page requests no further frames"
            );
        });

        cx.update(|window, cx| {
            window.click("settings-motion-reduced", cx);
            window.render_frame(cx);
            window.click("nav-software", cx);
            window.render_frame(cx);
            window.click("nav-settings", cx);
            window.render_frame(cx);
        });
        let reduced_level = view.read_with(cx, |view, _| {
            assert!(view.page_motion.is_some(), "reduced transition state");
            view.resolved_appearance.motion
        });
        assert_eq!(reduced_level, EffectiveMotion::Reduced);
        assert_eq!(theme::motion_spec(reduced_level).page_offset, px(0.));
        cx.update(|window, cx| {
            assert_eq!(
                window.find("settings-page").bounds().origin.x,
                px(0.),
                "reduced motion does not displace the page"
            );
            assert!(
                window.simulate_next_frame(cx) > 0,
                "reduced motion still fades"
            );
            window.render_frame(cx);
        });
        cx.executor().advance_clock(Duration::from_millis(120));
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
            assert_eq!(window.simulate_next_frame(cx), 0);
        });
        view.read_with(cx, |view, _| assert!(view.page_motion.is_none()));
    }

    #[gpui_kit::test]
    fn uninstall_modal_enters_as_one_surface_without_spinning(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
            motion: MotionPreference::Full,
            ..UiSettings::default()
        }));
        let (view, cx) = open_view_with_appearance(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend,
            SharedAppearanceSource::new(supported_mica_system()),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        begin_uninstall(cx);
        let initial_motion = view.read_with(cx, |view, _| {
            let motion = view.modal_motion.expect("modal entrance state");
            assert_eq!(motion.spec, theme::motion_spec(EffectiveMotion::Full));
            motion.spec
        });
        let (initial_width, card_width) = cx.update(|window, _| {
            (
                window.find("modal-entrance").bounds().size.width,
                window.find("modal-card").bounds().size.width,
            )
        });
        assert!(
            (initial_width - card_width * initial_motion.modal_scale).abs() <= px(1.),
            "the whole modal starts at the configured scale: {initial_width:?} vs {card_width:?}"
        );

        cx.executor().advance_clock(Duration::from_millis(110));
        cx.update(|window, cx| {
            assert!(window.simulate_next_frame(cx) > 0);
            window.render_frame(cx);
        });
        let middle_width = cx.update(|window, _| window.find("modal-entrance").bounds().size.width);
        assert!(middle_width > initial_width && middle_width < card_width);

        cx.executor().advance_clock(Duration::from_millis(140));
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        });
        cx.update(|window, cx| {
            assert_eq!(
                window.find("modal-entrance").bounds().size.width,
                card_width
            );
            assert_eq!(window.simulate_next_frame(cx), 0);
        });

        cx.update(|window, cx| {
            window.click("uninstall-cancel", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            assert!(view.modal_motion.is_none());
        });
    }

    #[gpui_kit::test]
    fn settings_wheel_scroll_eases_without_backlog_only_in_full_motion(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
            motion: MotionPreference::Full,
            ..UiSettings::default()
        }));
        let (view, cx) = open_view_with_appearance(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend,
            SharedAppearanceSource::new(supported_mica_system()),
        );
        cx.run_until_parked();
        let handle = cx.windows()[0];
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| window.render_frame(cx));
        settle_scroll(cx);
        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
        });
        for _ in 0..20 {
            cx.executor().advance_clock(Duration::from_millis(16));
            cx.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.render_frame(cx);
            });
        }

        for _ in 0..3 {
            cx.update(|window, cx| {
                window.scroll(
                    "settings-scroll-body",
                    ScrollDelta::Pixels(point(px(0.), px(-120.))),
                    cx,
                );
            });
        }
        let start_offset = view.read_with(cx, |view, _| view.settings_scroll.offset().y);
        assert_eq!(
            start_offset,
            px(0.),
            "wheel input is applied on later frames"
        );

        let mut previous = start_offset;
        let mut saw_intermediate = false;
        for _ in 0..50 {
            cx.executor().advance_clock(Duration::from_millis(16));
            cx.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.render_frame(cx);
            });
            let offset = view.read_with(cx, |view, _| view.settings_scroll.offset().y);
            assert!(
                offset <= previous + px(0.01),
                "full-motion wheel scrolling stays monotonic: {previous:?} -> {offset:?}"
            );
            if offset < previous && offset > px(-150.) {
                saw_intermediate = true;
            }
            previous = offset;
        }
        assert!(
            saw_intermediate,
            "wheel scrolling has visible intermediate frames"
        );
        let settled = previous;
        assert!(
            settled <= px(-359.) && settled >= px(-361.),
            "rapid wheel input reaches its full target: {settled:?}"
        );
        cx.update(|window, cx| {
            assert_eq!(
                window.simulate_next_frame(cx),
                0,
                "settled smooth scrolling stops requesting frames"
            );
        });

        for (preference, expected) in [
            (MotionPreference::Reduced, px(-300.)),
            (MotionPreference::Off, px(-240.)),
        ] {
            cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    view.set_motion_preference(preference, window, cx);
                });
                view.update(cx, |view, _| {
                    view.settings_scroll.set_offset(point(px(0.), px(0.)));
                });
                window.render_frame(cx);
                window.scroll(
                    "settings-scroll-body",
                    ScrollDelta::Pixels(point(px(0.), expected)),
                    cx,
                );
            });
            cx.run_until_parked();
            let offset = view.read_with(cx, |view, _| view.settings_scroll.offset().y);
            assert_eq!(
                offset, expected,
                "reduced and off motion scroll directly without gliding"
            );
            cx.update(|window, cx| {
                assert_eq!(window.simulate_next_frame(cx), 0);
            });
        }
    }

    #[gpui_kit::test]
    fn custom_base_and_accent_colors_derive_readable_scales(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let system = SystemAppearance::default();
        let (view, cx) = open_view_with_appearance(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend.clone(),
            SharedAppearanceSource::new(system),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        tall_settings_window(cx);
        open_settings_panel(cx);

        // A color chosen in the custom base picker updates the window, saves,
        // and derives the whole surface scale instead of requiring per-color
        // configuration.
        let base_color = unis_core::Rgb::new(214, 168, 96);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                let picker = view.base_picker.clone();
                picker.update(cx, |picker, cx| {
                    picker.update_color(theme::color(base_color), window, cx);
                });
            });
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(
                view.settings.base_palette,
                BasePalettePreference::Custom(ColorHex::from_rgb(214, 168, 96))
            );
            assert_eq!(
                view.resolved_appearance.palette,
                view.settings.appearance().resolve(&system).palette
            );
            assert_eq!(
                backend.last_saved().map(|settings| settings.base_palette),
                Some(BasePalettePreference::Custom(ColorHex::from_rgb(
                    214, 168, 96
                )))
            );
        });

        // A bright, low-contrast custom accent is kept as the requested value
        // and resolved into an accessible scale with readable text and focus.
        let requested = ColorHex::from_rgb(255, 248, 0);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                let picker = view.accent_picker.clone();
                picker.update(cx, |picker, cx| {
                    picker.update_color(theme::color(unis_core::Rgb::new(255, 248, 0)), window, cx);
                });
            });
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings.accent, AccentPreference::Custom(requested));
            assert_eq!(view.resolved_appearance.requested_accent, requested);
            assert!(view.resolved_appearance.accent_adjusted);
            assert_ne!(view.resolved_appearance.resolved_accent, requested);
            let palette = view.resolved_appearance.palette;
            assert!(palette.accent.contrast(palette.surface) >= 3.0);
            assert!(palette.accent_foreground.contrast(palette.accent) >= 4.5);
            assert!(
                palette.focus.contrast(palette.background) >= 3.0
                    && palette.focus.contrast(palette.surface) >= 3.0
            );
            let with_blue = AppearanceSettings {
                accent: AccentPreference::Preset(AccentPreset::Blue),
                ..view.settings.appearance()
            }
            .resolve(&system)
            .palette;
            assert_eq!(palette.danger, with_blue.danger);
            assert_eq!(palette.danger_foreground, with_blue.danger_foreground);
            assert_eq!(palette.warning, with_blue.warning);
            assert_eq!(palette.success, with_blue.success);
        });
        let saved = backend.last_saved().expect("custom accent saved");
        assert_eq!(saved.accent, AccentPreference::Custom(requested));
        assert_eq!(
            saved.base_palette,
            BasePalettePreference::Custom(ColorHex::from_rgb(214, 168, 96))
        );

        // Choosing the system accent again restores following Windows and
        // keeps the saved custom base tone.
        cx.update(|window, cx| {
            window.click("settings-accent-system", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings.accent, AccentPreference::System);
            assert_eq!(view.resolved_appearance.requested_accent, system.accent);
            assert_eq!(
                view.resolved_appearance.palette.accent,
                view.settings.appearance().resolve(&system).palette.accent
            );
            assert_eq!(
                view.settings.base_palette,
                BasePalettePreference::Custom(ColorHex::from_rgb(214, 168, 96))
            );
        });
    }

    #[gpui_kit::test]
    fn appearance_changes_apply_when_background_save_fails(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        backend.set_save_error(Some("access denied"));
        let system = SystemAppearance::default();
        let (view, cx) = open_view_with_appearance(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend.clone(),
            SharedAppearanceSource::new(system),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        tall_settings_window(cx);
        open_settings_panel(cx);

        cx.update(|window, cx| {
            window.click("settings-base-sage", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| {
            assert_eq!(view.settings.base_palette, BasePalettePreference::Sage);
            assert_eq!(
                view.resolved_appearance.palette.background,
                AppearanceSettings {
                    base_palette: BasePalettePreference::Sage,
                    ..AppearanceSettings::default()
                }
                .resolve(&system)
                .palette
                .background
            );
            assert!(
                cx.theme().background == theme::color(view.resolved_appearance.palette.background)
            );
            assert!(view.settings_error.is_some());
            assert_eq!(view.page, super::InventoryPage::Settings);
            assert!(view.modal.is_none());
        });
        assert!(backend.saved().is_empty());
        cx.update(|window, _| assert!(window.try_find("settings-error").is_some()));

        backend.set_save_error(None);
        cx.update(|window, cx| {
            window.click("settings-motion-reduced", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.settings_error.is_none());
            assert_eq!(view.settings.base_palette, BasePalettePreference::Sage);
            assert_eq!(view.settings.motion, MotionPreference::Reduced);
        });
        let saved = backend.last_saved().expect("retry saved");
        assert_eq!(saved.base_palette, BasePalettePreference::Sage);
        assert_eq!(saved.motion, MotionPreference::Reduced);
    }

    #[gpui_kit::test]
    fn appearance_options_are_labelled_and_keyboard_operable(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let (view, cx) = open_view_with_appearance(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend.clone(),
            SharedAppearanceSource::new(SystemAppearance::default()),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        tall_settings_window(cx);
        open_settings_panel(cx);
        cx.update(|window, _| {
            for (id, label) in [
                ("settings-theme-system", "Follow system"),
                ("settings-theme-light", "Light"),
                ("settings-theme-dark", "Dark"),
                ("settings-base-neutral", "Neutral gray"),
                ("settings-base-sage", "Sage"),
                ("settings-accent-system", "Follow Windows accent color"),
                ("settings-accent-blue", "Blue"),
                ("settings-material-system", "Follow system"),
                ("settings-material-solid", "Solid"),
                ("settings-motion-system", "Follow Windows"),
                ("settings-motion-full", "Full"),
                ("settings-motion-reduced", "Reduced"),
                ("settings-motion-off", "Off"),
            ] {
                assert_eq!(window.find(id).label(), Some(label), "{id}");
            }
            assert_eq!(window.find("settings-theme-system").checked(), Some(true));
            assert_eq!(window.find("settings-accent-system").checked(), Some(true));
            assert_eq!(window.find("settings-motion-system").checked(), Some(true));
        });

        let mut reached = false;
        for _ in 0..80 {
            cx.update(|window, cx| {
                window.focus_next(cx);
                window.render_frame(cx);
            });
            let focused = cx.update(|window, _| {
                window
                    .try_find("settings-motion-reduced")
                    .and_then(|snapshot| snapshot.focused())
                    .unwrap_or(false)
            });
            if focused {
                reached = true;
                break;
            }
        }
        assert!(reached, "Tab must reach the motion options");
        let keystroke = cx.update(|_, cx| {
            Keystroke::parse_with_os("space", cx.platform_info().os).expect("valid keystroke")
        });
        cx.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(KeyUpEvent { keystroke });
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings.motion, MotionPreference::Reduced);
            assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Reduced);
        });
        assert_eq!(
            backend.last_saved().map(|settings| settings.motion),
            Some(MotionPreference::Reduced)
        );
        cx.update(|window, _| {
            assert_eq!(window.find("settings-motion-reduced").checked(), Some(true));
            assert_eq!(
                window.find("settings-motion-reduced").label(),
                Some("Reduced")
            );
        });
    }

    #[gpui_kit::test]
    fn base_tone_previews_fit_at_supported_scales(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let (_, cx) = open_view_with_appearance(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend,
            SharedAppearanceSource::new(SystemAppearance::default()),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        tall_settings_window(cx);
        open_settings_panel(cx);
        let handle = cx.windows()[0];
        let previews = [
            ("settings-base-neutral", "settings-base-preview-neutral"),
            ("settings-base-cool", "settings-base-preview-cool"),
            ("settings-base-warm", "settings-base-preview-warm"),
            ("settings-base-sage", "settings-base-preview-sage"),
            ("settings-base-custom", "settings-base-preview-custom"),
        ];
        for locale_id in ["settings-language-en", "settings-language-zh"] {
            cx.simulate_window_scale_factor_change(handle, 1.0);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.click("settings-cat-general", cx);
                window.render_frame(cx);
                window.click(locale_id, cx);
                window.render_frame(cx);
                window.click("settings-cat-appearance", cx);
                window.render_frame(cx);
            });
            cx.run_until_parked();
            for scale in [1.0_f32, 1.25, 1.5, 2.0] {
                cx.simulate_window_scale_factor_change(handle, scale);
                cx.simulate_window_resize(handle, size(px(900.), px(560.)));
                cx.update(|window, cx| {
                    window.render_frame(cx);
                    let page = window.find("settings-page").bounds();
                    for (tile_id, preview_id) in previews {
                        let tile = window.find(tile_id).bounds();
                        let preview = window.find(preview_id).bounds();
                        assert!(tile.size.width > px(0.), "{tile_id} visible at {scale}");
                        assert!(
                            preview.size.width > px(0.) && preview.size.height > px(0.),
                            "{preview_id} renders a preview at {scale}"
                        );
                        assert!(
                            preview.origin.x >= tile.origin.x - px(1.)
                                && preview.origin.x + preview.size.width
                                    <= tile.origin.x + tile.size.width + px(1.),
                            "{preview_id} stays inside its tile at {scale}"
                        );
                        assert!(
                            preview.origin.x >= page.origin.x
                                && preview.origin.x + preview.size.width
                                    <= page.origin.x + page.size.width + px(1.),
                            "{preview_id} stays inside the page at {scale}"
                        );
                    }
                });
            }
        }
    }

    #[gpui_kit::test]
    fn keyboard_moves_between_search_and_table(cx: &mut TestAppContext) {
        let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(
                view.read(cx)
                    .search
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
            );
        });

        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| {
            window.render_frame(cx);
            let table = view.read(cx).table.clone();
            assert!(table.read(cx).focus_handle(cx).is_focused(window));
        });

        cx.simulate_keystrokes("ctrl-f");
        cx.update(|window, cx| {
            window.render_frame(cx);
            let search = view.read(cx).search.clone();
            assert!(search.read(cx).focus_handle(cx).is_focused(window));
        });
    }

    #[gpui_kit::test]
    fn shows_error_state_and_retries(cx: &mut TestAppContext) {
        let (view, cx) = open_view(
            cx,
            FakeSource::sequence([Err("registry read failed".to_string()), Ok(fixture_apps())]),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| {
            assert!(view.snapshot.is_none());
            assert_eq!(view.error.as_deref(), Some("registry read failed"));
            assert_eq!(view.table.read(cx).delegate().rows_count(cx), 0);
        });

        cx.update(|window, cx| {
            window.click("retry-load", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| {
            assert!(view.error.is_none());
            assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
        });
    }

    #[gpui_kit::test]
    fn empty_inventory_shows_empty_state(cx: &mut TestAppContext) {
        let (view, cx) = open_view(cx, FakeSource::ok(Vec::new()), Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.snapshot.is_some());
            assert!(view.error.is_none());
        });
    }

    #[gpui_kit::test]
    fn layout_keeps_list_and_details_visible_at_supported_scales(cx: &mut TestAppContext) {
        let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        let handle = cx.windows()[0];
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                let search = window.find("search-container").bounds();
                let list = window.find("list-area").bounds();
                let details = window.find("details-pane").bounds();
                assert!(search.size.width > px(100.), "search width at {scale}");
                assert!(list.size.width > px(100.), "list width at {scale}");
                assert!(list.size.height > px(100.), "list height at {scale}");
                assert!(details.size.width > px(200.), "details width at {scale}");
                assert!(details.size.height > px(300.), "details height at {scale}");
                assert!(
                    list.origin.x + list.size.width <= details.origin.x + px(1.),
                    "list overlaps details at {scale}"
                );
                assert!(
                    details.origin.x + details.size.width <= px(901.),
                    "details leaves window at {scale}"
                );
                let columns = view.read_with(cx, |view, cx| {
                    view.table.read(cx).delegate().display_column_widths()
                });
                let columns_width: i32 = columns.to_array().into_iter().map(i32::from).sum();
                assert!(
                    columns_width < i32::from(u16::MAX),
                    "column widths overflow at {scale}"
                );
                assert!(
                    px(columns_width as f32) <= list.size.width + px(1.),
                    "columns ({columns_width}px) wider than the list ({}) at {scale}",
                    list.size.width
                );
                for (width, minimum) in columns.to_array().into_iter().zip([
                    unis_core::NAME_COLUMN_MIN_WIDTH,
                    unis_core::PUBLISHER_COLUMN_MIN_WIDTH,
                    unis_core::VERSION_COLUMN_MIN_WIDTH,
                    unis_core::SIZE_COLUMN_MIN_WIDTH,
                    unis_core::INSTALL_DATE_COLUMN_MIN_WIDTH,
                ]) {
                    assert!(width >= minimum, "column below minimum at {scale}");
                }
            });
        }
        view.read_with(cx, |view, cx| {
            assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
        });
    }

    #[gpui_kit::test]
    fn details_copy_buttons_copy_full_values_or_hide_without_them(cx: &mut TestAppContext) {
        let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        let expected = [
            (
                "copy-install-location",
                r"C:\Program Files\Contoso",
                "Copy “Install location”",
            ),
            (
                "copy-uninstall-command",
                r"C:\Program Files\Contoso\uninstall.exe",
                "Copy “Uninstall command”",
            ),
            (
                "copy-quiet-uninstall-command",
                r"C:\Program Files\Contoso\uninstall.exe /S",
                "Copy “Quiet uninstall command”",
            ),
        ];
        cx.update(|window, _| {
            assert!(window.try_find("app-details-scroll").is_some());
        });
        for (id, value, label) in expected {
            cx.update(|window, cx| {
                assert_eq!(window.find(id).label(), Some(label));
                window.click(id, cx);
                window.render_frame(cx);
            });
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some(value),
                "{id} copies its whole value"
            );
        }

        cx.simulate_input("fabrikam");
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert_eq!(view.selected_id.as_deref(), Some("fabrikam"));
        });
        cx.update(|window, _| {
            assert!(window.try_find("copy-install-location").is_none());
            assert!(window.try_find("copy-uninstall-command").is_none());
            assert!(window.try_find("copy-quiet-uninstall-command").is_none());
        });
    }

    fn begin_uninstall(cx: &mut gpui_kit::VisualTestContext) {
        cx.update(|window, cx| {
            window.click("uninstall-app", cx);
            window.render_frame(cx);
        });
    }

    fn run_uninstall(cx: &mut gpui_kit::VisualTestContext) {
        cx.update(|window, cx| {
            window.click("uninstall-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
    }

    fn open_cleanup_confirm(cx: &mut gpui_kit::VisualTestContext) {
        cx.update(|window, cx| window.click("clean-leftovers", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
    }

    fn open_scan_from_toolbar(cx: &mut gpui_kit::VisualTestContext) {
        cx.update(|window, cx| {
            window.click("scan-uninstalled", cx);
            window.render_frame(cx);
        });
    }

    fn settle_scroll(cx: &mut gpui_kit::VisualTestContext) {
        for _ in 0..40 {
            cx.executor().advance_clock(Duration::from_millis(16));
            cx.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.render_frame(cx);
            });
        }
    }

    fn submit_manual_scan(cx: &mut gpui_kit::VisualTestContext, target: &str) {
        cx.simulate_input(target);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
    }

    fn close_leftover_preview(cx: &mut gpui_kit::VisualTestContext) {
        cx.update(|window, cx| {
            window.click("leftover-done", cx);
            window.render_frame(cx);
        });
    }

    fn scan_global_calls(actions: &FakeActions) -> usize {
        actions
            .calls()
            .iter()
            .filter(|call| call.as_str() == "scan_global")
            .count()
    }

    fn scan_target_calls(actions: &FakeActions) -> Vec<String> {
        actions
            .calls()
            .into_iter()
            .filter(|call| call.starts_with("scan_target:"))
            .collect()
    }

    #[gpui_kit::test]
    fn uninstall_dialog_builds_plan_and_switches_mode(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::ZhCn,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        begin_uninstall(cx);
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::UninstallConfirm { app, mode, plan }) => {
                assert_eq!(app.id, "contoso");
                assert_eq!(*mode, UninstallMode::Silent);
                let plan = plan.as_ref().expect("plan");
                assert_eq!(plan.mode, UninstallMode::Silent);
                assert!(plan.requires_elevation);
            }
            _ => panic!("expected uninstall confirmation"),
        });
        cx.update(|window, _| {
            assert!(window.try_find("uninstall-confirm").is_some());
            assert_eq!(
                window.find("uninstall-confirm").label(),
                Some("卸载并检查残留")
            );
            assert!(window.try_find("uninstall-guide-vendor").is_some());
            assert!(window.try_find("uninstall-guide-unis").is_some());
            assert!(window.try_find("uninstall-mode-interactive").is_some());
            assert!(window.try_find("uninstall-mode-silent").is_some());
        });

        cx.update(|window, cx| {
            window.click("uninstall-mode-interactive", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::UninstallConfirm { mode, plan, .. }) => {
                assert_eq!(*mode, UninstallMode::Interactive);
                assert_eq!(
                    plan.as_ref().expect("plan").mode,
                    UninstallMode::Interactive
                );
            }
            _ => panic!("expected uninstall confirmation"),
        });
        let calls: Vec<String> = actions
            .calls()
            .into_iter()
            .filter(|call| call.starts_with("plan:"))
            .collect();
        assert_eq!(
            calls,
            vec![
                "plan:contoso:Silent".to_string(),
                "plan:contoso:Interactive".to_string()
            ]
        );
    }

    #[gpui_kit::test]
    fn plan_error_keeps_dialog_open_and_blocks_execution(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_plan_error("the application has no usable uninstall command");
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        cx.update(|window, cx| {
            window.click("uninstall-confirm", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::UninstallConfirm { plan, .. }) => {
                assert!(plan.is_err());
            }
            _ => panic!("expected uninstall confirmation"),
        });
        assert!(
            !actions
                .calls()
                .iter()
                .any(|call| call.starts_with("execute:"))
        );
    }

    #[gpui_kit::test]
    fn scans_uninstalled_leftovers_from_toolbar_dialog(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| {
            window.click("scan-uninstalled", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::ScanInput { .. })));
        });
        cx.update(|window, _| {
            assert!(window.try_find("scan-target-input").is_some());
            assert!(window.try_find("scan-dialog-start").is_some());
        });

        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            assert!(window.try_find("scan-dialog-error").is_some());
        });
        assert!(
            !actions
                .calls()
                .iter()
                .any(|call| call.starts_with("scan_target:"))
        );

        cx.simulate_input("Contoso");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers {
                view: preview,
                app_name,
                reboot_required,
                cleanup,
                ..
            }) => {
                assert_eq!(app_name, "Contoso");
                assert!(!reboot_required);
                assert!(matches!(cleanup, CleanupState::Idle));
                assert_eq!(preview.read(cx).session().summary().selected_count, 2);
            }
            _ => panic!("expected manual leftover preview"),
        });
        assert_eq!(
            actions
                .calls()
                .iter()
                .filter(|call| call.starts_with("scan_target:"))
                .cloned()
                .collect::<Vec<_>>(),
            vec!["scan_target:Contoso".to_string()]
        );
    }

    #[gpui_kit::test]
    fn manual_leftover_scan_failure_stays_in_the_workspace_with_retry(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_scan_result(Err("Contoso registry access failed".to_string()));
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("scan-uninstalled", cx);
            window.render_frame(cx);
        });
        cx.simulate_input("Contoso");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none(), "a failed scan stays in the workspace");
            let outcome = view.tasks.outcome().expect("scan failure outcome");
            assert_eq!(outcome.tone, NoticeTone::Warning);
            assert_eq!(outcome.title, "Couldn't scan for leftovers");
            assert!(outcome.body.contains("Contoso registry access failed"));
            assert_eq!(
                outcome.action,
                Some(TaskOutcomeAction::RetryScan(ScanRetry::Target(
                    "Contoso".to_string()
                )))
            );
        });
        cx.update(|window, _| {
            assert!(window.try_find("task-outcome").is_some());
            assert!(window.try_find("task-outcome-retry").is_some());
            assert!(window.try_find("task-outcome-dismiss").is_some());
        });
    }

    #[gpui_kit::test]
    fn scan_dialog_puts_global_scan_first_and_keeps_exact_name_secondary(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        open_scan_from_toolbar(cx);
        cx.update(|window, _| {
            let global = window.find("scan-global-section").bounds();
            let exact = window.find("scan-exact-section").bounds();
            let input = window.find("scan-target-input").bounds();
            assert_eq!(window.find("scan-global").label(), Some("Scan this PC"));
            assert_eq!(
                window.find("scan-dialog-start").label(),
                Some("Scan by exact name")
            );
            assert!(
                global.origin.y + global.size.height <= exact.origin.y,
                "global scan card must come before the exact-name section: {global:?} vs {exact:?}"
            );
            assert!(
                input.origin.y >= exact.origin.y,
                "the exact-name input belongs to the secondary section"
            );
        });
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::ScanInput { .. })));
        });
    }

    #[gpui_kit::test]
    fn cancelled_global_scan_reports_its_phase_and_offers_retry_without_caching(
        cx: &mut TestAppContext,
    ) {
        let actions = Arc::new(FakeActions::new());
        actions.set_scan_action_result(Err(ScanActionError::Cancelled(
            LeftoverScanPhase::ScanningFiles,
        )));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        open_scan_from_toolbar(cx);
        cx.update(|window, cx| {
            window.click("scan-global", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(
                view.modal.is_none(),
                "a cancelled scan is reported in the workspace, not another dialog"
            );
            assert!(view.leftover_cache.global.is_none());
            let outcome = view.tasks.outcome().expect("cancel outcome");
            assert_eq!(outcome.tone, NoticeTone::Info);
            assert_eq!(outcome.title, "Scan cancelled");
            assert!(
                outcome.body.contains("Checking files and shortcuts"),
                "{}",
                outcome.body
            );
            assert!(
                outcome.body.contains("No results were saved"),
                "{}",
                outcome.body
            );
            assert_eq!(
                outcome.action,
                Some(TaskOutcomeAction::RetryScan(ScanRetry::Global))
            );
        });
        cx.update(|window, _| {
            assert!(window.try_find("task-outcome").is_some());
            assert!(window.try_find("task-outcome-retry").is_some());
        });
        assert_eq!(scan_global_calls(&actions), 1);
        assert!(!actions.calls().iter().any(|call| call == "clean"));
        cx.update(|window, cx| {
            window.click("task-outcome-retry", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            scan_global_calls(&actions),
            2,
            "retrying from the outcome starts the same scan again"
        );
    }

    #[gpui_kit::test]
    fn cancelled_exact_name_scan_keeps_the_target_for_retry(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_scan_action_result(Err(ScanActionError::Cancelled(
            LeftoverScanPhase::SearchingRegistry,
        )));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        open_scan_from_toolbar(cx);
        cx.simulate_input("Contoso");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            assert!(view.leftover_cache.targets.is_empty());
            let outcome = view.tasks.outcome().expect("cancel outcome");
            assert_eq!(outcome.tone, NoticeTone::Info);
            assert_eq!(outcome.title, "Scan cancelled");
            assert!(
                outcome.body.contains("Looking for registry matches"),
                "{}",
                outcome.body
            );
            assert!(
                outcome.body.contains("No results were saved"),
                "{}",
                outcome.body
            );
            assert_eq!(
                outcome.action,
                Some(TaskOutcomeAction::RetryScan(ScanRetry::Target(
                    "Contoso".to_string()
                )))
            );
        });
        cx.update(|window, _| {
            assert!(window.try_find("task-outcome-retry").is_some());
        });
        assert_eq!(
            scan_target_calls(&actions),
            vec!["scan_target:Contoso".to_string()]
        );
        assert!(!actions.calls().iter().any(|call| call == "clean"));

        cx.update(|window, cx| {
            window.click("task-outcome-retry", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            scan_target_calls(&actions),
            vec![
                "scan_target:Contoso".to_string(),
                "scan_target:Contoso".to_string()
            ]
        );
    }

    #[gpui_kit::test]
    fn task_dock_tracks_scan_phase_and_cancels_without_losing_the_task(cx: &mut TestAppContext) {
        let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
        cx.run_until_parked();
        let start = cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                let start = view.tasks.start(
                    "Scanning this PC for leftovers…".to_string(),
                    TaskStage::Scan(LeftoverScanProgress::default()),
                );
                cx.notify();
                start
            })
        });
        let id = start.id;
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            assert!(window.try_find("task-dock").is_some());
            assert!(window.try_find("scan-progress").is_some());
            assert!(window.try_find("scan-progress-stage").is_some());
            assert!(window.try_find("scan-progress-bar").is_some());
            assert!(window.try_find("scan-progress-cancel").is_some());
            assert!(window.try_find("scan-progress-units").is_none());
            assert!(
                window.try_find("scan-progress-location").is_none(),
                "the checked path stays folded into details"
            );
            assert!(window.try_find("task-details").is_none());
        });
        let progress = LeftoverScanProgress {
            phase: LeftoverScanPhase::ScanningFiles,
            phase_index: 2,
            phase_count: 5,
            completed_units: 1,
            total_units: 3,
            entries_examined: 128,
            candidates_found: 4,
            current_location: Some(r"C:\Program Files\Contoso".to_string()),
        };
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.apply_scan_progress(id, progress.clone(), cx);
            });
        });
        view.read_with(cx, |view, _| {
            let task = view.tasks.active().expect("scan task");
            assert!(!task.is_cancelling());
            assert_eq!(task.stage(), &TaskStage::Scan(progress.clone()));
        });
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            assert!(window.try_find("scan-progress-units").is_some());
            assert!(window.try_find("scan-progress-entries").is_some());
            assert!(window.try_find("scan-progress-candidates").is_some());
            assert!(window.try_find("scan-progress-location").is_none());
        });

        cx.update(|window, cx| {
            window.click("task-details-toggle", cx);
            window.render_frame(cx);
        });
        cx.update(|window, _| {
            assert!(window.try_find("task-details").is_some());
            assert!(window.try_find("task-detail-phase").is_some());
            assert!(window.try_find("scan-progress-location").is_some());
        });

        cx.update(|window, cx| {
            window.click("scan-progress-cancel", cx);
            window.render_frame(cx);
        });
        assert!(start.cancel.load(Ordering::SeqCst));
        cx.update(|window, _| {
            assert!(window.try_find("scan-progress-cancelling").is_some());
            assert_eq!(
                window.find("scan-progress-cancel").label(),
                Some("Cancelling…")
            );
            assert_eq!(window.find("scan-progress-cancel").disabled(), Some(true));
        });
        view.read_with(cx, |view, _| {
            assert!(view.tasks.active().expect("task").is_cancelling());
        });

        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.apply_scan_progress(id, LeftoverScanProgress::default(), cx);
            });
        });
        view.read_with(cx, |view, _| {
            let task = view.tasks.active().expect("task");
            assert!(task.is_cancelling());
            assert_eq!(task.stage(), &TaskStage::Scan(progress.clone()));
        });

        // Escape hides the task view; the task keeps running and stays reachable.
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.tasks.active().is_some());
            assert!(view.tasks.strip_visible());
            assert!(view.tasks.outcome().is_none());
            assert!(start.cancel.load(Ordering::SeqCst));
        });
        cx.update(|window, _| {
            assert!(window.try_find("task-strip").is_some());
            assert!(window.try_find("task-dock").is_none());
            assert!(window.find("task-strip-summary").bounds().size.width > px(0.));
        });

        cx.update(|window, cx| {
            window.click("task-strip-view", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(view.tasks.dock_visible());
            assert_eq!(
                view.tasks.active().map(|task| task.stage()),
                Some(&TaskStage::Scan(progress))
            );
        });
        cx.update(|window, _| {
            assert!(window.try_find("scan-progress-stage").is_some());
            assert!(window.try_find("scan-progress-cancelling").is_some());
        });
    }

    #[gpui_kit::test]
    fn task_dock_fits_at_supported_scales_and_both_languages(cx: &mut TestAppContext) {
        let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
        cx.run_until_parked();
        let progress = LeftoverScanProgress {
            phase: LeftoverScanPhase::ScanningFiles,
            phase_index: 2,
            phase_count: 5,
            completed_units: 1,
            total_units: 4,
            entries_examined: 21_000,
            candidates_found: 340,
            current_location: Some(
                r"C:\Users\Contoso\AppData\Local\Programs\OldApp\resources\locales\en-US\messages.json"
                    .to_string(),
            ),
        };
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.tasks.start(
                    "Scanning this PC for leftovers…".to_string(),
                    TaskStage::Scan(progress.clone()),
                );
                view.tasks.toggle_details();
                cx.notify();
            });
        });
        let handle = cx.windows()[0];
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                let dock = window.find("task-dock").bounds();
                let cancel = window.find("scan-progress-cancel").bounds();
                let bar = window.find("scan-progress-bar").bounds();
                let toggle = window.find("task-details-toggle").bounds();
                assert!(dock.origin.x >= px(0.) && dock.origin.y >= px(0.));
                assert!(
                    dock.origin.x + dock.size.width <= px(901.),
                    "task dock overflows horizontally at {scale}"
                );
                assert!(
                    dock.origin.y + dock.size.height <= px(561.),
                    "task dock overflows vertically at {scale}"
                );
                assert!(
                    cancel.size.width > px(0.),
                    "task cancel button visible at {scale}"
                );
                assert!(cancel.origin.x + cancel.size.width <= px(901.));
                assert!(cancel.origin.y + cancel.size.height <= px(561.));
                assert!(bar.size.width > px(0.), "progress bar visible at {scale}");
                assert!(
                    toggle.size.width > px(0.),
                    "details disclosure visible at {scale}"
                );
            });
        }

        // The dock localizes and follows theme changes while the task keeps its context.
        cx.update(|window, cx| {
            window.click("language-toggle", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| assert_eq!(view.locale, Locale::ZhCn));
        cx.update(|window, _| {
            assert_eq!(
                window.find("scan-progress-cancel").label(),
                Some("取消扫描")
            );
            assert_eq!(window.find("task-hide").label(), Some("隐藏"));
            assert!(window.try_find("task-dock").is_some());
        });
        cx.update(|window, cx| {
            window.click("theme-toggle", cx);
            window.render_frame(cx);
        });
        cx.update(|_, cx| assert!(cx.theme().is_dark()));
        view.read_with(cx, |view, _| {
            assert_eq!(
                view.tasks.active().map(|task| task.stage()),
                Some(&TaskStage::Scan(progress))
            );
        });
    }

    #[gpui_kit::test]
    fn cancelled_leftover_rescan_keeps_previous_results_and_selection(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        cx.update(|window, cx| {
            window.click("leftover-item-0", cx);
            window.render_frame(cx);
        });
        actions.push_scan_action_result(Err(ScanActionError::Cancelled(
            LeftoverScanPhase::ScanningRegistry,
        )));
        cx.update(|window, cx| {
            window.click("leftover-rescan", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(matches!(
                view.tasks.active().map(|task| task.stage()),
                Some(TaskStage::Scan(_))
            ));
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers {
                view: preview,
                cleanup: CleanupState::ScanCancelled(phase),
                ..
            }) => {
                assert_eq!(*phase, LeftoverScanPhase::ScanningRegistry);
                let session = preview.read(cx).session();
                assert_eq!(session.preview().counts().needs_review, 1);
                assert_eq!(session.preview().counts().safe_to_clean, 2);
                assert_eq!(session.summary().selected_count, 1);
            }
            _ => panic!("expected cancelled rescan to keep previous preview"),
        });
        cx.update(|window, _| {
            assert!(window.try_find("leftover-scan-cancelled").is_some());
        });
        let calls = actions.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|call| call.as_str() == "scan:contoso:baseline")
                .count(),
            2
        );
        assert!(!calls.iter().any(|call| call == "clean"));
    }

    #[gpui_kit::test]
    fn cancelled_cleanup_rescan_keeps_preview_without_confirming_cleanup(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_scan_result(Ok(global_leftover_session()));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        open_scan_from_toolbar(cx);
        cx.update(|window, cx| window.click("scan-global", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("leftover-item-0", cx);
            window.click("leftover-item-1", cx);
            window.render_frame(cx);
        });
        close_leftover_preview(cx);
        open_scan_from_toolbar(cx);
        cx.update(|window, cx| window.click("scan-global", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        actions.push_verify_action_result(Err(ScanActionError::Cancelled(
            LeftoverScanPhase::SearchingRegistry,
        )));
        cx.update(|window, cx| {
            window.click("clean-leftovers", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(matches!(
                view.tasks.active().map(|task| task.stage()),
                Some(TaskStage::Scan(_))
            ));
            assert!(
                view.modal.is_none(),
                "progress runs in the workspace instead of covering the preview"
            );
            assert!(view.detached_review.is_some());
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers {
                view: preview,
                cleanup: CleanupState::ScanCancelled(phase),
                ..
            }) => {
                assert_eq!(*phase, LeftoverScanPhase::SearchingRegistry);
                assert_eq!(preview.read(cx).session().summary().selected_count, 2);
            }
            _ => panic!("expected cancelled cleanup verify to return to preview"),
        });
        cx.update(|window, _| {
            assert!(window.try_find("leftover-scan-cancelled").is_some());
            assert!(window.try_find("leftover-cleanup-confirm").is_none());
        });
        let calls = actions.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|call| call.as_str() == "verify_selected")
                .count(),
            1
        );
        assert_eq!(scan_global_calls(&actions), 1);
        assert!(
            !calls
                .iter()
                .any(|call| call == "clean" || call == "clean_permanent")
        );
        assert!(actions.cleaned_targets().is_empty());
    }

    #[gpui_kit::test]
    fn cancelled_global_rescan_keeps_cached_results(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_scan_result(Ok(global_leftover_session()));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        open_scan_from_toolbar(cx);
        cx.update(|window, cx| window.click("scan-global", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("leftover-item-0", cx);
            window.render_frame(cx);
        });
        assert_eq!(scan_global_calls(&actions), 1);

        actions.push_scan_action_result(Err(ScanActionError::Cancelled(
            LeftoverScanPhase::ScanningFiles,
        )));
        cx.update(|window, cx| {
            window.click("leftover-rescan", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(scan_global_calls(&actions), 2);
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers {
                view: preview,
                cleanup: CleanupState::ScanCancelled(phase),
                rescan,
                ..
            }) => {
                assert_eq!(*phase, LeftoverScanPhase::ScanningFiles);
                assert!(matches!(rescan, LeftoverRescan::Global));
                let session = preview.read(cx).session();
                assert_eq!(session.preview().counts().needs_review, 2);
                assert_eq!(session.summary().selected_count, 1);
            }
            _ => panic!("expected cancelled global rescan to keep previous preview"),
        });
        cx.update(|window, _| {
            assert!(window.try_find("leftover-scan-cancelled").is_some());
        });
        close_leftover_preview(cx);

        open_scan_from_toolbar(cx);
        cx.update(|window, _| {
            assert_eq!(
                window.find("scan-global").label(),
                Some("View last results")
            );
        });
        cx.update(|window, cx| window.click("scan-global", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            scan_global_calls(&actions),
            2,
            "a cancelled rescan must not invalidate the cached global results"
        );
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers {
                view: preview,
                cleanup,
                ..
            }) => {
                assert!(matches!(cleanup, CleanupState::Idle));
                assert_eq!(
                    preview.read(cx).session().preview().counts().needs_review,
                    2
                );
            }
            _ => panic!("expected cached global leftover preview"),
        });
    }

    #[gpui_kit::test]
    fn cancelled_post_uninstall_scan_shows_info_notice(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_scan_action_result(Err(ScanActionError::Cancelled(
            LeftoverScanPhase::SearchingRegistry,
        )));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::sequence([
                Ok(fixture_apps()),
                Ok(Vec::new()),
                Ok(Vec::new()),
                Ok(Vec::new()),
            ]),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let outcome = view.tasks.outcome().expect("post-uninstall scan outcome");
            assert_eq!(outcome.tone, NoticeTone::Info);
            assert_eq!(outcome.title, "Leftover scan cancelled");
            assert!(outcome.body.contains("Contoso Editor"), "{}", outcome.body);
            assert!(
                outcome.body.contains("Looking for registry matches"),
                "{}",
                outcome.body
            );
            assert!(outcome.action.is_none());
        });
        assert!(!actions.calls().iter().any(|call| call == "clean"));
    }

    #[gpui_kit::test]
    fn manual_leftover_scan_opens_cleanup_confirm_without_redundant_rescan(
        cx: &mut TestAppContext,
    ) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("scan-uninstalled", cx);
            window.render_frame(cx);
        });
        cx.simulate_input("Contoso");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        open_cleanup_confirm(cx);
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::CleanupConfirm { .. })));
        });
        let calls = actions.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|call| call.as_str() == "scan_target:Contoso")
                .count(),
            1,
            "clicking clean on a fresh manual scan must not run a redundant full rescan"
        );
        assert!(
            !calls.iter().any(|call| call == "verify_selected"),
            "a fresh manual scan transitions directly to confirmation"
        );
        assert!(!calls.iter().any(|call| call == "clean"));
    }

    #[gpui_kit::test]
    fn manual_leftover_scan_runs_fresh_and_preserves_review_selection(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        open_scan_from_toolbar(cx);
        submit_manual_scan(cx, "Contoso");
        assert_eq!(
            scan_target_calls(&actions),
            vec!["scan_target:Contoso".to_string()]
        );
        cx.update(|window, cx| {
            window.click("leftover-clear-selection", cx);
            window.render_frame(cx);
        });
        let review_id = view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers { view: preview, .. }) => {
                assert_eq!(preview.read(cx).session().summary().selected_count, 0);
                preview.entity_id()
            }
            _ => panic!("expected manual leftover preview"),
        });
        close_leftover_preview(cx);

        open_scan_from_toolbar(cx);
        submit_manual_scan(cx, "  contoso  ");
        assert_eq!(
            scan_target_calls(&actions),
            vec![
                "scan_target:Contoso".to_string(),
                "scan_target:contoso".to_string(),
            ],
            "explicitly clicking scan by exact name must always run a fresh backend scan"
        );
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers {
                view: preview,
                app_name,
                ..
            }) => {
                assert_eq!(app_name, "contoso");
                assert_eq!(preview.entity_id(), review_id);
                assert_eq!(
                    preview.read(cx).session().summary().selected_count,
                    0,
                    "re-running a scan for a parked target still preserves the user's selection"
                );
            }
            _ => panic!("expected refreshed manual leftover preview"),
        });

        actions.push_scan_result(Ok(leftover_session_filtered(|target| {
            matches!(target, LeftoverTarget::RegistryKey(_))
        })));
        cx.update(|window, cx| {
            window.click("leftover-rescan", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            scan_target_calls(&actions),
            vec![
                "scan_target:Contoso".to_string(),
                "scan_target:contoso".to_string(),
                "scan_target:contoso".to_string(),
            ]
        );
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers { view: preview, .. }) => {
                let session = preview.read(cx).session();
                assert_eq!(session.preview().counts().total(), 1);
                assert_eq!(
                    session.summary().selected_count,
                    0,
                    "an explicit rescan keeps both selected and cleared choices"
                );
            }
            _ => panic!("expected rescanned manual leftover preview"),
        });
        close_leftover_preview(cx);

        actions.push_scan_result(Ok(leftover_session_filtered(|_| false)));
        open_scan_from_toolbar(cx);
        submit_manual_scan(cx, "EmptyApp");
        view.read_with(cx, |view, _| {
            assert!(
                !view.leftover_cache.targets.contains_key("emptyapp"),
                "empty scan results must never be cached"
            );
        });
        close_leftover_preview(cx);
        open_scan_from_toolbar(cx);
        submit_manual_scan(cx, "Fabrikam Viewer");
        assert_eq!(
            scan_target_calls(&actions),
            vec![
                "scan_target:Contoso".to_string(),
                "scan_target:contoso".to_string(),
                "scan_target:contoso".to_string(),
                "scan_target:EmptyApp".to_string(),
                "scan_target:Fabrikam Viewer".to_string(),
            ]
        );
    }

    #[gpui_kit::test]
    fn successful_cleanup_invalidates_cached_leftover_scans(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        open_scan_from_toolbar(cx);
        submit_manual_scan(cx, "Contoso");
        assert_eq!(scan_target_calls(&actions).len(), 1);

        open_cleanup_confirm(cx);
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::CleanupConfirm { .. })));
        });
        assert_eq!(
            scan_target_calls(&actions).len(),
            1,
            "fresh manual scan goes straight to confirmation without rescanning"
        );

        cx.update(|window, cx| {
            window.click("leftover-cleanup-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let outcome = view.tasks.outcome().expect("cleanup success outcome");
            assert_eq!(outcome.tone, NoticeTone::Success);
            assert_eq!(outcome.title, "Leftovers cleaned");
            assert_eq!(outcome.action, Some(TaskOutcomeAction::ViewBackups));
        });
        cx.update(|window, cx| {
            window.click("task-outcome-dismiss", cx);
            window.render_frame(cx);
        });

        open_scan_from_toolbar(cx);
        submit_manual_scan(cx, "Contoso");
        assert_eq!(
            scan_target_calls(&actions).len(),
            2,
            "a successful cleanup clears cached scan results"
        );
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::Leftovers { .. })));
        });
    }

    #[gpui_kit::test]
    fn global_leftover_scan_shows_review_only_preview(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_scan_result(Ok(global_leftover_session()));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("scan-uninstalled", cx);
            window.render_frame(cx);
        });
        cx.update(|window, _| {
            assert!(window.try_find("scan-global-section").is_some());
            assert!(window.try_find("scan-global").is_some());
        });
        cx.update(|window, cx| {
            window.click("scan-global", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers {
                view: preview,
                app_name,
                reboot_required,
                rescan,
                cleanup,
                ..
            }) => {
                assert_eq!(app_name, "This PC");
                assert!(!reboot_required);
                assert!(matches!(rescan, LeftoverRescan::Global));
                assert!(matches!(cleanup, CleanupState::Idle));
                let session = preview.read(cx).session();
                let counts = session.preview().counts();
                assert_eq!(counts.safe_to_clean, 0);
                assert_eq!(counts.needs_review, 2);
                assert_eq!(counts.protected, 0);
                assert_eq!(session.summary().selected_count, 0);
            }
            _ => panic!("expected global leftover preview"),
        });
        cx.update(|window, _| {
            assert!(window.try_find("leftover-global-notice").is_some());
        });
        assert_eq!(
            actions
                .calls()
                .iter()
                .filter(|call| call.as_str() == "scan_global")
                .count(),
            1
        );
    }

    #[gpui_kit::test]
    fn global_leftover_scan_failure_shows_notice(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_scan_result(Err("Contoso discovery failed".to_string()));
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("scan-uninstalled", cx);
            window.render_frame(cx);
        });
        cx.update(|window, cx| {
            window.click("scan-global", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let outcome = view.tasks.outcome().expect("global scan failure outcome");
            assert_eq!(outcome.tone, NoticeTone::Warning);
            assert_eq!(outcome.title, "Couldn't scan for leftovers");
            assert!(
                outcome.body.contains("Contoso discovery failed"),
                "{}",
                outcome.body
            );
            assert_eq!(
                outcome.action,
                Some(TaskOutcomeAction::RetryScan(ScanRetry::Global))
            );
        });
    }

    #[gpui_kit::test]
    fn global_leftover_scan_verifies_selected_items_when_reopened_from_cache(
        cx: &mut TestAppContext,
    ) {
        let actions = Arc::new(FakeActions::new());
        actions.set_scan_result(Ok(global_leftover_session()));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("scan-uninstalled", cx);
            window.render_frame(cx);
        });
        cx.update(|window, cx| {
            window.click("scan-global", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("leftover-item-0", cx);
            window.click("leftover-item-1", cx);
            window.render_frame(cx);
        });
        // Close and reopen via "View last results" so the review comes from cache.
        close_leftover_preview(cx);
        open_scan_from_toolbar(cx);
        cx.update(|window, cx| window.click("scan-global", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers {
                view: preview,
                rescan,
                freshness,
                ..
            }) => {
                assert!(matches!(rescan, LeftoverRescan::Global));
                assert_eq!(*freshness, ReviewFreshness::CachedOrStale);
                assert_eq!(preview.read(cx).session().summary().selected_count, 2);
            }
            _ => panic!("expected cached global leftover preview"),
        });

        let kept = PathBuf::from(r"C:\Users\Contoso\AppData\Local\OldApp");
        actions.push_verify_result(Ok(global_leftover_session_filtered(
            |target| matches!(target, LeftoverTarget::FileSystem(path) if path == &kept),
        )));

        open_cleanup_confirm(cx);
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::CleanupConfirm {
                view: preview,
                rescan,
                ..
            }) => {
                assert!(matches!(rescan, LeftoverRescan::Global));
                let session = preview.read(cx).session();
                assert_eq!(session.summary().selected_count, 1);
                assert_eq!(
                    session.selected_targets(),
                    vec![LeftoverTarget::FileSystem(kept.clone())]
                );
            }
            _ => panic!("expected cleanup confirmation"),
        });
        let calls = actions.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|call| call.as_str() == "scan_global")
                .count(),
            1,
            "cached global cleanup verifies selected items instead of re-running a full global scan"
        );
        assert_eq!(
            calls
                .iter()
                .filter(|call| call.as_str() == "verify_selected")
                .count(),
            1
        );
        assert!(!calls.iter().any(|call| call == "clean"));
    }

    #[gpui_kit::test]
    fn global_leftover_scan_uses_localized_scope(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_scan_result(Ok(global_leftover_session()));
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::ZhCn);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("scan-uninstalled", cx);
            window.render_frame(cx);
        });
        cx.update(|window, cx| {
            window.click("scan-global", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::Leftovers { app_name, .. }) => assert_eq!(app_name, "本机"),
            _ => panic!("expected global leftover preview"),
        });
    }

    #[gpui_kit::test]
    fn global_leftover_scan_reuses_cache_until_rescan(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_scan_result(Ok(global_leftover_session()));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        open_scan_from_toolbar(cx);
        cx.update(|window, cx| window.click("scan-global", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(scan_global_calls(&actions), 1);
        cx.update(|window, cx| {
            window.click("leftover-item-0", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers { view: preview, .. }) => {
                assert_eq!(preview.read(cx).session().summary().selected_count, 1);
            }
            _ => panic!("expected global leftover preview"),
        });
        close_leftover_preview(cx);
        view.read_with(cx, |view, _| assert!(view.modal.is_none()));

        open_scan_from_toolbar(cx);
        cx.update(|window, _| {
            assert!(window.try_find("scan-global-section").is_some());
            assert_eq!(
                window.find("scan-global").label(),
                Some("View last results")
            );
        });
        cx.update(|window, cx| window.click("scan-global", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            scan_global_calls(&actions),
            1,
            "reopening a cached global scan must not rescan"
        );
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers { view: preview, .. }) => {
                assert_eq!(
                    preview.read(cx).session().summary().selected_count,
                    1,
                    "the cached review keeps the user's selection"
                );
                assert_eq!(
                    preview.read(cx).session().preview().counts().needs_review,
                    2
                );
            }
            _ => panic!("expected cached global leftover preview"),
        });

        let kept = PathBuf::from(r"C:\Program Files\OldApp");
        actions.push_scan_result(Ok(global_leftover_session_filtered(
            |target| matches!(target, LeftoverTarget::FileSystem(path) if path == &kept),
        )));
        cx.update(|window, cx| {
            window.click("leftover-rescan", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(scan_global_calls(&actions), 2);
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers {
                view: preview,
                cleanup,
                ..
            }) => {
                assert!(matches!(cleanup, CleanupState::Idle));
                let session = preview.read(cx).session();
                assert_eq!(session.preview().counts().needs_review, 1);
                assert_eq!(
                    session.summary().selected_count,
                    1,
                    "explicit rescan keeps the user's choice for surviving items"
                );
            }
            _ => panic!("expected rescanned global leftover preview"),
        });

        actions.push_scan_result(Err("Contoso discovery failed".to_string()));
        cx.update(|window, cx| {
            window.click("leftover-rescan", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(scan_global_calls(&actions), 3);
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers {
                view: preview,
                cleanup: CleanupState::RefreshFailed(error),
                ..
            }) => {
                assert!(error.contains("Contoso discovery failed"));
                assert_eq!(
                    preview.read(cx).session().preview().counts().needs_review,
                    1
                );
                assert_eq!(preview.read(cx).session().summary().selected_count, 1);
            }
            _ => panic!("expected rescan failure to keep previous results"),
        });
        cx.update(|window, _| assert!(window.try_find("leftover-refresh-error").is_some()));
        close_leftover_preview(cx);

        open_scan_from_toolbar(cx);
        cx.update(|window, cx| window.click("scan-global", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(scan_global_calls(&actions), 3);
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers { view: preview, .. }) => {
                assert_eq!(
                    preview.read(cx).session().preview().counts().needs_review,
                    1
                );
            }
            _ => panic!("expected cached refreshed global preview"),
        });
    }

    #[gpui_kit::test]
    fn uninstall_flow_scans_and_cleans_only_after_confirmation(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::sequence([
                Ok(fixture_apps()),
                Ok(Vec::new()),
                Ok(Vec::new()),
                Ok(Vec::new()),
            ]),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);

        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers {
                view: preview,
                app_name,
                reboot_required,
                cleanup,
                ..
            }) => {
                assert_eq!(app_name, "Contoso Editor");
                assert!(!reboot_required);
                assert!(matches!(cleanup, CleanupState::Idle));
                assert_eq!(preview.read(cx).session().summary().selected_count, 2);
            }
            _ => panic!("expected leftovers preview"),
        });
        cx.update(|window, _| {
            assert!(
                window.try_find("leftover-after-uninstall-guide").is_some(),
                "the guided flow keeps its uninstall context in the cleanup review"
            );
        });
        let calls = actions.calls();
        let baseline_index = calls
            .iter()
            .position(|call| call == "baseline:contoso")
            .expect("baseline captured");
        let execute_index = calls
            .iter()
            .position(|call| call == "execute:contoso")
            .expect("uninstall executed");
        let scan_index = calls
            .iter()
            .position(|call| call == "scan:contoso:baseline")
            .expect("after-uninstall scan uses the baseline");
        assert!(baseline_index < execute_index);
        assert!(execute_index < scan_index);
        assert!(!calls.contains(&"clean".to_string()));

        open_cleanup_confirm(cx);
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::CleanupConfirm { .. })));
        });
        assert!(!actions.calls().contains(&"clean".to_string()));
        cx.update(|window, _| {
            assert!(window.try_find("leftover-cleanup-confirm").is_some());
            assert!(window.try_find("leftover-cleanup-back").is_some());
        });

        cx.update(|window, cx| {
            window.click("leftover-cleanup-back", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::Leftovers { .. })));
        });
        open_cleanup_confirm(cx);
        cx.update(|window, cx| {
            window.click("leftover-cleanup-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let outcome = view.tasks.outcome().expect("cleanup success outcome");
            assert_eq!(outcome.tone, NoticeTone::Success);
            assert_eq!(outcome.title, "Leftovers cleaned");
            assert_eq!(outcome.action, Some(TaskOutcomeAction::ViewBackups));
        });
        assert_eq!(
            actions
                .calls()
                .iter()
                .filter(|call| call.as_str() == "clean")
                .count(),
            1
        );
    }

    #[gpui_kit::test]
    fn uninstall_receipt_reports_verification_and_quarantine(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_verification(UninstallVerification {
            state: RemovalState::StillPresent,
            registration_present: Some(true),
            installation_present: Some(true),
        });
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::sequence([
                Ok(fixture_apps()),
                Ok(Vec::new()),
                Ok(Vec::new()),
                Ok(Vec::new()),
            ]),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);

        view.read_with(cx, |view, _| {
            let receipt = view
                .uninstall_receipt
                .as_ref()
                .expect("receipt after the vendor uninstaller exits");
            assert_eq!(receipt.verification.state, RemovalState::StillPresent);
            assert_eq!(receipt.verification.registration_present, Some(true));
            assert_eq!(receipt.verification.installation_present, Some(true));
            assert!(receipt.cleanup.backup_id.is_none());
        });
        let calls = actions.calls();
        let execute = calls
            .iter()
            .position(|call| call == "execute:contoso")
            .expect("execute");
        let verify = calls
            .iter()
            .position(|call| call == "verify:contoso")
            .expect("verify after exit");
        let scan = calls
            .iter()
            .position(|call| call == "scan:contoso:baseline")
            .expect("scan");
        assert!(execute < verify && verify < scan);
        cx.update(|window, _| {
            assert!(window.try_find("leftover-uninstall-receipt").is_some());
        });

        open_cleanup_confirm(cx);
        cx.update(|window, cx| {
            window.click("leftover-cleanup-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        let expected_backup = cleanup_manifest();
        view.read_with(cx, |view, _| {
            let receipt = view
                .tasks
                .outcome()
                .and_then(|outcome| outcome.receipt.as_ref())
                .expect("cleanup outcome keeps the receipt");
            assert_eq!(
                receipt.cleanup.backup_id.as_deref(),
                Some(expected_backup.id.as_str())
            );
            assert_eq!(
                receipt.cleanup.quarantined_targets,
                expected_backup.entries.len()
            );
            assert!(receipt.cleanup.permanent_deleted_targets == 0);
        });
        cx.update(|window, _| {
            assert!(window.try_find("task-outcome-receipt").is_some());
        });
    }

    #[gpui_kit::test]
    fn cleanup_can_delete_permanently_without_backup(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_clean_outcome(Ok(CleanupOutcome::Deleted {
            deleted_targets: 2,
            skipped_targets: 1,
        }));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        open_cleanup_confirm(cx);
        cx.update(|window, cx| {
            assert!(window.try_find("leftover-cleanup-backup").is_some());
            window.click("leftover-cleanup-backup", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::CleanupConfirm {
                mode: CleanupMode::Permanent,
                ..
            }) => {}
            _ => panic!("expected permanent cleanup confirmation"),
        });
        cx.update(|window, cx| {
            window.click("leftover-cleanup-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let outcome = view
                .tasks
                .outcome()
                .expect("permanent cleanup success outcome");
            assert_eq!(outcome.tone, NoticeTone::Success);
            assert_eq!(outcome.title, "Leftovers permanently deleted");
            assert!(
                outcome.body.contains("No backup was created"),
                "{}",
                outcome.body
            );
            assert!(
                outcome
                    .body
                    .contains("1 selected item(s) no longer existed"),
                "{}",
                outcome.body
            );
            assert!(outcome.action.is_none());
        });
        assert!(actions.calls().iter().any(|call| call == "clean_permanent"));
        assert!(!actions.calls().iter().any(|call| call == "clean"));
    }

    #[gpui_kit::test]
    fn cleanup_failure_returns_to_preview_with_error(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_clean_result(Err("Contoso data is in use".to_string()));
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        open_cleanup_confirm(cx);
        cx.update(|window, cx| {
            window.click("leftover-cleanup-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let outcome = view.tasks.outcome().expect("cleanup failure outcome");
            assert_eq!(outcome.tone, NoticeTone::Error);
            assert_eq!(outcome.title, "Couldn't clean leftovers");
            assert_eq!(outcome.action, Some(TaskOutcomeAction::ReviewLeftovers));
        });
        cx.update(|window, cx| {
            window.click("task-outcome-review", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers {
                cleanup: CleanupState::Failed(error),
                view: preview,
                ..
            }) => {
                assert_eq!(error, "Contoso data is in use");
                assert_eq!(preview.read(cx).session().summary().selected_count, 2);
            }
            _ => panic!("expected leftover preview with failure"),
        });
        cx.update(|window, _| {
            assert!(window.try_find("leftover-cleanup-error").is_some());
        });
    }

    #[gpui_kit::test]
    fn cleanup_reports_nothing_to_do_when_targets_already_disappeared(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_clean_outcome(Ok(CleanupOutcome::NothingToDo));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        open_cleanup_confirm(cx);
        cx.update(|window, cx| {
            window.click("leftover-cleanup-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let outcome = view.tasks.outcome().expect("nothing-to-clean outcome");
            assert_eq!(outcome.tone, NoticeTone::Info);
            assert_eq!(outcome.title, "No leftovers to clean");
            assert!(outcome.body.contains("already removed"), "{}", outcome.body);
            assert!(
                outcome.body.contains("no backup was created"),
                "{}",
                outcome.body
            );
            assert!(outcome.action.is_none());
        });
        assert_eq!(
            actions
                .calls()
                .iter()
                .filter(|call| call.as_str() == "clean")
                .count(),
            1
        );
    }

    #[gpui_kit::test]
    fn cleanup_rescan_drops_vanished_leftovers_and_preserves_choices(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        cx.update(|window, cx| {
            window.click("leftover-item-2", cx);
            window.render_frame(cx);
        });
        // Mark the review stale (as after being parked over the staleness threshold).
        cx.update(|_, cx| {
            view.update(cx, |view, _| {
                if let Some(Modal::Leftovers { freshness, .. }) = &mut view.modal {
                    *freshness = ReviewFreshness::CachedOrStale;
                }
            });
        });
        view.read_with(cx, |view, cx| {
            let Some(Modal::Leftovers { view: preview, .. }) = &view.modal else {
                panic!("expected leftovers preview");
            };
            assert_eq!(preview.read(cx).session().summary().selected_count, 3);
        });

        let install_folder = PathBuf::from(r"C:\Program Files\Contoso");
        let review_folder = PathBuf::from(r"C:\Users\Contoso\AppData\Local\Contoso");
        actions.push_verify_result(Ok(leftover_session_filtered(
            |target| !matches!(target, LeftoverTarget::FileSystem(path) if path == &install_folder),
        )));

        open_cleanup_confirm(cx);
        let expected = view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::CleanupConfirm {
                view: preview, ..
            }) => {
                let session = preview.read(cx).session();
                assert_eq!(session.summary().selected_count, 2);
                let selected = session.selected_targets();
                assert!(
                    selected
                        .iter()
                        .any(|target| matches!(target, LeftoverTarget::RegistryKey(_)))
                );
                assert!(selected.iter().any(
                    |target| matches!(target, LeftoverTarget::FileSystem(path) if path == &review_folder)
                ));
                assert!(!selected.iter().any(
                    |target| matches!(target, LeftoverTarget::FileSystem(path) if path == &install_folder)
                ));
                selected
            }
            _ => panic!("expected cleanup confirmation"),
        });
        let calls = actions.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|call| call.as_str() == "scan:contoso:baseline")
                .count(),
            1
        );
        assert_eq!(
            calls
                .iter()
                .filter(|call| call.as_str() == "verify_selected")
                .count(),
            1
        );
        assert!(!calls.iter().any(|call| call == "clean"));

        cx.update(|window, cx| {
            window.click("leftover-cleanup-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(actions.cleaned_targets(), vec![expected]);
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let outcome = view.tasks.outcome().expect("cleanup success outcome");
            assert_eq!(outcome.tone, NoticeTone::Success);
            assert_eq!(outcome.title, "Leftovers cleaned");
            assert_eq!(outcome.action, Some(TaskOutcomeAction::ViewBackups));
            assert!(
                view.detached_review.is_none(),
                "cleaned items must not remain recoverable as a stale preview"
            );
        });
        cx.update(|window, _| {
            assert!(window.try_find("review-strip").is_none());
            assert!(window.try_find("task-outcome-backups").is_some());
        });
        cx.update(|window, cx| {
            window.click("task-outcome-backups", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::Backups { .. })));
            assert!(view.tasks.outcome().is_none());
        });
    }

    #[gpui_kit::test]
    fn cleanup_rescan_reports_nothing_left_without_running_cleanup(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        cx.update(|_, cx| {
            view.update(cx, |view, _| {
                if let Some(Modal::Leftovers { freshness, .. }) = &mut view.modal {
                    *freshness = ReviewFreshness::CachedOrStale;
                }
            });
        });
        actions.push_verify_result(Ok(leftover_session_filtered(|_| false)));
        cx.update(|window, cx| {
            window.click("clean-leftovers", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(matches!(
                view.tasks.active().map(|task| task.stage()),
                Some(TaskStage::Scan(_))
            ));
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let outcome = view.tasks.outcome().expect("no-leftovers outcome");
            assert_eq!(outcome.tone, NoticeTone::Info);
            assert_eq!(outcome.title, "No leftovers to clean");
            assert!(outcome.body.contains("already removed"), "{}", outcome.body);
            assert!(outcome.action.is_none());
        });
        let calls = actions.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|call| call.as_str() == "verify_selected")
                .count(),
            1
        );
        assert!(
            !calls
                .iter()
                .any(|call| call == "clean" || call == "clean_permanent")
        );
    }

    #[gpui_kit::test]
    fn cleanup_rescan_failure_keeps_preview_and_allows_retry(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        cx.update(|_, cx| {
            view.update(cx, |view, _| {
                if let Some(Modal::Leftovers { freshness, .. }) = &mut view.modal {
                    *freshness = ReviewFreshness::CachedOrStale;
                }
            });
        });
        actions.push_verify_result(Err("Contoso registry is busy".to_string()));

        open_cleanup_confirm(cx);
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers {
                cleanup: CleanupState::RescanFailed(error),
                view: preview,
                ..
            }) => {
                assert_eq!(error, "Contoso registry is busy");
                assert_eq!(preview.read(cx).session().summary().selected_count, 2);
            }
            _ => panic!("expected leftovers preview with rescan error"),
        });
        cx.update(|window, _| {
            assert!(window.try_find("leftover-rescan-error").is_some());
            assert!(window.try_find("leftover-cleanup-error").is_none());
        });
        assert!(!actions.calls().iter().any(|call| call == "clean"));

        open_cleanup_confirm(cx);
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::CleanupConfirm { .. })));
        });
    }

    #[gpui_kit::test]
    fn cleanup_rescan_returns_to_preview_when_only_protected_items_remain(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        cx.update(|_, cx| {
            view.update(cx, |view, _| {
                if let Some(Modal::Leftovers { freshness, .. }) = &mut view.modal {
                    *freshness = ReviewFreshness::CachedOrStale;
                }
            });
        });
        let protected = PathBuf::from(r"C:\Program Files\Contoso\link");
        actions.push_verify_result(Ok(leftover_session_filtered(
            |target| matches!(target, LeftoverTarget::FileSystem(path) if path == &protected),
        )));

        open_cleanup_confirm(cx);
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers {
                cleanup,
                view: preview,
                ..
            }) => {
                assert!(matches!(cleanup, CleanupState::Idle));
                let session = preview.read(cx).session();
                assert_eq!(session.summary().selected_count, 0);
                let counts = session.preview().counts();
                assert_eq!(counts.total(), 1);
                assert_eq!(counts.protected, 1);
            }
            _ => panic!("expected refreshed leftovers preview"),
        });
        let calls = actions.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|call| call.as_str() == "verify_selected")
                .count(),
            1
        );
        assert!(!calls.iter().any(|call| call == "clean"));
    }

    #[gpui_kit::test]
    fn cleanup_success_mentions_targets_that_already_disappeared(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_clean_outcome(Ok(CleanupOutcome::Completed {
            manifest: cleanup_manifest(),
            skipped_targets: 1,
        }));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        open_cleanup_confirm(cx);
        cx.update(|window, cx| {
            window.click("leftover-cleanup-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            let outcome = view.tasks.outcome().expect("cleanup success outcome");
            assert_eq!(outcome.tone, NoticeTone::Success);
            assert!(
                outcome
                    .body
                    .contains("1 selected item(s) no longer existed"),
                "{}",
                outcome.body
            );
            assert!(
                outcome.body.contains("backup 1700000000-contoso"),
                "{}",
                outcome.body
            );
        });
    }

    #[test]
    fn cleanup_cancelled_messages_explain_progress_and_rollback() {
        let nothing_moved = CleanupCancellation {
            phase: CleanupPhase::CheckingOccupancy,
            completed_targets: 0,
            total_targets: 3,
            rolled_back: true,
            mode: CleanupMode::Backup,
        };
        let rolled_back = CleanupCancellation {
            phase: CleanupPhase::Capturing,
            completed_targets: 1,
            total_targets: 3,
            rolled_back: true,
            mode: CleanupMode::Backup,
        };
        let incomplete = CleanupCancellation {
            phase: CleanupPhase::Capturing,
            completed_targets: 2,
            total_targets: 3,
            rolled_back: false,
            mode: CleanupMode::Backup,
        };
        let permanent_nothing = CleanupCancellation {
            phase: CleanupPhase::Deleting,
            completed_targets: 0,
            total_targets: 3,
            rolled_back: true,
            mode: CleanupMode::Permanent,
        };
        let permanent_partial = CleanupCancellation {
            phase: CleanupPhase::Deleting,
            completed_targets: 1,
            total_targets: 3,
            rolled_back: false,
            mode: CleanupMode::Permanent,
        };

        let en = Locale::En.strings();
        assert_eq!(
            cleanup_cancelled_message(&nothing_moved, en),
            en.leftover_cleanup_cancelled_nothing_moved
        );
        let message = cleanup_cancelled_message(&rolled_back, en);
        assert!(message.contains("1 of 3"), "{message}");
        let message = cleanup_cancelled_message(&incomplete, en);
        assert!(message.contains("2 of 3"), "{message}");
        assert!(message.contains(".staging-*"), "{message}");
        assert_eq!(
            cleanup_cancelled_message(&permanent_nothing, en),
            en.leftover_cleanup_cancelled_permanent_nothing
        );
        let message = cleanup_cancelled_message(&permanent_partial, en);
        assert!(message.contains("permanently deleting 1 of 3"), "{message}");
        assert!(message.contains("cannot be restored"), "{message}");

        let zh = Locale::ZhCn.strings();
        assert_eq!(
            cleanup_cancelled_message(&nothing_moved, zh),
            zh.leftover_cleanup_cancelled_nothing_moved
        );
        let message = cleanup_cancelled_message(&rolled_back, zh);
        assert!(message.contains("1 / 3"), "{message}");
        let message = cleanup_cancelled_message(&incomplete, zh);
        assert!(message.contains("2 / 3"), "{message}");
        assert_eq!(
            cleanup_cancelled_message(&permanent_nothing, zh),
            zh.leftover_cleanup_cancelled_permanent_nothing
        );
        let message = cleanup_cancelled_message(&permanent_partial, zh);
        assert!(message.contains("已永久删除 1 / 3"), "{message}");
        assert!(message.contains("无法还原"), "{message}");
    }

    #[gpui_kit::test]
    fn cleanup_task_dock_tracks_stage_and_survives_hiding(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        let start = cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                let start = view.tasks.start(
                    "Backing up and cleaning leftovers…".to_string(),
                    TaskStage::Cleanup {
                        progress: CleanupProgress {
                            phase: CleanupPhase::CheckingOccupancy,
                            completed_targets: 0,
                            total_targets: 2,
                        },
                        mode: CleanupMode::Backup,
                    },
                );
                cx.notify();
                start
            })
        });
        let id = start.id;
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            assert!(window.try_find("task-dock").is_some());
            assert!(window.try_find("cleanup-progress").is_some());
            assert!(window.try_find("cleanup-progress-stage").is_some());
            assert!(window.try_find("cleanup-progress-cancel").is_some());
            assert!(window.try_find("cleanup-progress-count").is_none());
        });

        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.apply_cleanup_progress(
                    id,
                    CleanupProgress {
                        phase: CleanupPhase::Capturing,
                        completed_targets: 1,
                        total_targets: 2,
                    },
                    cx,
                );
            });
        });
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            assert!(window.try_find("cleanup-progress-count").is_some());
        });
        cx.update(|window, cx| {
            window.click("cleanup-progress-cancel", cx);
            window.render_frame(cx);
        });
        assert!(start.cancel.load(Ordering::SeqCst));
        view.read_with(cx, |view, _| {
            let task = view.tasks.active().expect("cleanup task");
            assert!(task.is_cancelling());
            assert_eq!(
                task.stage(),
                &TaskStage::Cleanup {
                    progress: CleanupProgress {
                        phase: CleanupPhase::Capturing,
                        completed_targets: 1,
                        total_targets: 2,
                    },
                    mode: CleanupMode::Backup,
                }
            );
        });

        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.apply_cleanup_progress(
                    id,
                    CleanupProgress {
                        phase: CleanupPhase::Finalizing,
                        completed_targets: 2,
                        total_targets: 2,
                    },
                    cx,
                );
            });
        });
        view.read_with(cx, |view, _| {
            let task = view.tasks.active().expect("cleanup task");
            assert!(task.is_cancelling());
            assert!(matches!(
                task.stage(),
                TaskStage::Cleanup {
                    progress: CleanupProgress {
                        phase: CleanupPhase::Capturing,
                        ..
                    },
                    ..
                }
            ));
        });
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.tasks.strip_visible());
            assert!(view.tasks.active().is_some());
            assert!(view.modal.is_none());
        });
        cx.update(|window, _| {
            assert!(window.try_find("task-strip").is_some());
            assert!(window.try_find("task-dock").is_none());
        });
    }

    #[gpui_kit::test]
    fn cleanup_cancel_request_after_backup_published_reports_success(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        open_cleanup_confirm(cx);
        cx.update(|window, cx| {
            window.click("leftover-cleanup-confirm", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let task = view.tasks.active().expect("cleanup task");
            assert!(matches!(
                task.stage(),
                TaskStage::Cleanup {
                    progress: CleanupProgress {
                        phase: CleanupPhase::CheckingOccupancy,
                        total_targets: 2,
                        ..
                    },
                    mode: CleanupMode::Backup,
                }
            ));
            assert!(!task.is_cancelling());
        });
        cx.update(|window, cx| {
            window.click("cleanup-progress-cancel", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(view.tasks.active().expect("cleanup task").is_cancelling());
        });

        // The backup was already published when the cancel request arrived, so the
        // completed outcome must be reported as success rather than rolled back.
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let outcome = view.tasks.outcome().expect("cleanup success outcome");
            assert_eq!(outcome.tone, NoticeTone::Success);
            assert_eq!(outcome.title, "Leftovers cleaned");
            assert_eq!(outcome.action, Some(TaskOutcomeAction::ViewBackups));
        });
    }

    #[gpui_kit::test]
    fn cancelled_cleanup_reports_rollback_and_keeps_review_reachable(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_clean_outcome(Ok(CleanupOutcome::Cancelled(CleanupCancellation {
            phase: CleanupPhase::Capturing,
            completed_targets: 1,
            total_targets: 2,
            rolled_back: true,
            mode: CleanupMode::Backup,
        })));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        open_cleanup_confirm(cx);
        cx.update(|window, cx| {
            window.click("leftover-cleanup-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| {
            assert!(view.modal.is_none());
            let outcome = view.tasks.outcome().expect("cleanup cancellation outcome");
            assert_eq!(outcome.title, "Cleanup cancelled");
            assert_eq!(outcome.action, Some(TaskOutcomeAction::ReviewLeftovers));
            let review = view.detached_review.as_ref().expect("detached review");
            match &review.cleanup {
                CleanupState::Cancelled(cancellation) => {
                    assert_eq!(cancellation.phase, CleanupPhase::Capturing);
                    assert_eq!(cancellation.completed_targets, 1);
                    assert_eq!(cancellation.total_targets, 2);
                    assert!(cancellation.rolled_back);
                }
                _ => panic!("expected cleanup cancellation state"),
            }
            assert_eq!(review.view.read(cx).session().summary().selected_count, 2);
        });
        cx.update(|window, cx| {
            assert!(window.try_find("task-outcome-review").is_some());
            window.click("task-outcome-review", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(matches!(
                view.modal,
                Some(Modal::Leftovers {
                    cleanup: CleanupState::Cancelled(_),
                    ..
                })
            ));
        });
        cx.update(|window, _| {
            assert!(window.try_find("leftover-cleanup-cancelled").is_some());
            assert!(window.try_find("notice-view-backups").is_none());
        });
        let calls = actions.calls();
        assert_eq!(
            calls.iter().filter(|call| call.as_str() == "clean").count(),
            1
        );
        assert_eq!(
            calls
                .iter()
                .filter(|call| call.as_str() == "list_backups")
                .count(),
            1,
            "cancelled cleanup must not refresh the backup list again"
        );
    }

    #[gpui_kit::test]
    fn cancelled_cleanup_with_incomplete_rollback_warns_about_staging(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_clean_outcome(Ok(CleanupOutcome::Cancelled(CleanupCancellation {
            phase: CleanupPhase::Capturing,
            completed_targets: 2,
            total_targets: 3,
            rolled_back: false,
            mode: CleanupMode::Backup,
        })));
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        open_cleanup_confirm(cx);
        cx.update(|window, cx| {
            window.click("leftover-cleanup-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            let outcome = view.tasks.outcome().expect("cleanup cancellation outcome");
            assert_eq!(outcome.tone, NoticeTone::Warning);
            assert!(outcome.body.contains("staging"), "{}", outcome.body);
            assert_eq!(outcome.action, Some(TaskOutcomeAction::ReviewLeftovers));
            let review = view.detached_review.as_ref().expect("detached review");
            assert!(matches!(
                review.cleanup,
                CleanupState::Cancelled(CleanupCancellation {
                    rolled_back: false,
                    ..
                })
            ));
        });
        cx.update(|window, cx| {
            window.click("task-outcome-review", cx);
            window.render_frame(cx);
        });
        cx.update(|window, _| {
            assert!(window.try_find("leftover-cleanup-cancelled").is_some());
        });
    }

    #[gpui_kit::test]
    fn uninstall_still_scans_when_baseline_capture_is_unavailable(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_baseline_available(false);
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);

        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::Leftovers { .. })));
        });
        let calls = actions.calls();
        assert!(calls.contains(&"baseline:contoso".to_string()));
        assert!(calls.contains(&"scan:contoso:standalone".to_string()));
    }

    #[gpui_kit::test]
    fn uninstall_task_dock_tracks_stage_and_process_id(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        let start = cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                let start = view.tasks.start(
                    "Uninstalling Contoso Editor…".to_string(),
                    TaskStage::Uninstall {
                        stage: UninstallProgress::State(unis_core::JobState::Elevating),
                        pid: None,
                    },
                );
                cx.notify();
                start
            })
        });
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            assert!(window.try_find("task-dock").is_some());
            assert!(window.try_find("uninstall-progress").is_some());
            assert!(window.try_find("uninstall-progress-stage").is_some());
            assert!(window.try_find("uninstall-progress-pid").is_none());
        });
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.apply_uninstall_progress(
                    start.id,
                    UninstallProgress::ProcessStarted { pid: 4242 },
                    cx,
                );
            });
        });
        view.read_with(cx, |view, _| {
            let task = view.tasks.active().expect("uninstall task");
            assert_eq!(
                task.stage(),
                &TaskStage::Uninstall {
                    stage: UninstallProgress::State(unis_core::JobState::WaitingExit),
                    pid: Some(4242),
                }
            );
        });
        cx.update(|window, cx| {
            window.click("task-details-toggle", cx);
            window.render_frame(cx);
        });
        cx.update(|window, _| {
            assert!(window.try_find("uninstall-progress-pid").is_some());
        });
    }

    fn assert_dialog_keeps_title_bar_clear(
        window: &mut gpui_kit::Window,
        label: &str,
        footer_height: Pixels,
    ) {
        let title_bar = window.find("title-bar").bounds();
        let backdrop = window.find("modal-backdrop").bounds();
        let card = window.find("modal-card").bounds();
        let title_bottom = title_bar.origin.y + title_bar.size.height;
        let backdrop_bottom = px(560.) - footer_height;
        assert!(
            title_bar.size.height > px(0.),
            "title bar is not laid out at {label}"
        );
        assert!(
            backdrop.origin.y + px(0.5) >= title_bottom,
            "modal backdrop covers the title bar at {label}: backdrop {backdrop:?}, title bar {title_bar:?}"
        );
        assert!(
            backdrop.origin.x <= px(0.5) && backdrop.origin.x + backdrop.size.width >= px(899.5),
            "modal backdrop must span the window width below the title bar at {label}"
        );
        assert!(
            backdrop.origin.y + backdrop.size.height >= backdrop_bottom - px(0.5)
                && backdrop.origin.y + backdrop.size.height <= backdrop_bottom + px(0.5),
            "modal backdrop must stop at the workspace footer at {label}: {backdrop:?}, footer {footer_height:?}"
        );
        assert!(
            card.origin.y + px(0.5) >= title_bottom,
            "modal card overlaps the title bar at {label}"
        );
        assert!(
            card.origin.x >= px(0.)
                && card.origin.x + card.size.width <= px(900.5)
                && card.origin.y + card.size.height <= px(560.5),
            "modal card overflows the window at {label}"
        );
        for id in ["language-toggle", "theme-toggle"] {
            assert_eq!(
                window.find(id).disabled(),
                Some(true),
                "{id} must stay disabled while a dialog is open at {label}"
            );
        }
    }

    #[gpui_kit::test]
    fn dialogs_keep_the_title_bar_available_for_dragging(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        let handle = cx.windows()[0];
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_dialog_keeps_title_bar_clear(window, "uninstall confirmation at 100%", px(0.));
        });
        cx.update(|window, cx| {
            window.click("uninstall-cancel", cx);
            view.update(cx, |view, cx| {
                view.tasks.start(
                    "Uninstalling Contoso Editor…".to_string(),
                    TaskStage::Uninstall {
                        stage: UninstallProgress::State(unis_core::JobState::Elevating),
                        pid: None,
                    },
                );
                cx.notify();
            });
            window.render_frame(cx);
            window.click("open-backups", cx);
            window.render_frame(cx);
        });
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                assert_dialog_keeps_title_bar_clear(
                    window,
                    &format!("backups above a running task at {scale}x"),
                    metrics::TASK_DOCK_HEIGHT,
                );
            });
        }
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::Backups { .. })));
            assert!(view.tasks.active().is_some());
        });
    }

    #[gpui_kit::test]
    fn cancelled_uninstall_shows_result_without_scanning(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_execute_result(Ok(uninstall_result(ExitOutcome::UserCancelled, Some(1602))));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let outcome = view.tasks.outcome().expect("uninstall outcome");
            assert_eq!(outcome.tone, NoticeTone::Info);
            assert_eq!(outcome.title, "Uninstall cancelled");
            assert!(outcome.body.contains("Contoso Editor"), "{}", outcome.body);
        });
        assert!(!actions.calls().iter().any(|call| call.starts_with("scan:")));
    }

    #[gpui_kit::test]
    fn uninstall_wait_cancel_reaches_the_task_strip_without_losing_the_task(
        cx: &mut TestAppContext,
    ) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        let start = cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                let start = view.tasks.start(
                    "Uninstalling Contoso Editor…".to_string(),
                    TaskStage::Uninstall {
                        stage: UninstallProgress::State(unis_core::JobState::WaitingExit),
                        pid: Some(4242),
                    },
                );
                cx.notify();
                start
            })
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("uninstall-progress-cancel").is_some());
            window.click("uninstall-progress-cancel", cx);
            window.render_frame(cx);
        });
        assert!(start.cancel.load(Ordering::SeqCst));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let task = view.tasks.active().expect("uninstall task");
            assert!(task.is_cancelling());
            assert_eq!(task.cancel_effect(), CancelEffect::UninstallWait);
        });
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.tasks.strip_visible());
            assert!(view.tasks.active().is_some());
            assert_eq!(
                view.tasks.active().map(|task| task.stage()),
                Some(&TaskStage::Uninstall {
                    stage: UninstallProgress::State(unis_core::JobState::WaitingExit),
                    pid: Some(4242),
                })
            );
        });
        cx.update(|window, cx| {
            window.click("task-strip-view", cx);
            window.render_frame(cx);
        });
        cx.update(|window, _| {
            assert_eq!(
                window.find("uninstall-progress-cancel").label(),
                Some("Cancelling…")
            );
            assert_eq!(
                window.find("uninstall-progress-cancel").disabled(),
                Some(true)
            );
        });
    }

    #[gpui_kit::test]
    fn stopped_waiting_uninstall_shows_result_without_scanning(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let mut result = uninstall_result(ExitOutcome::WaitCancelled, None);
        result.process_left_running = true;
        actions.set_execute_result(Ok(result));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        view.read_with(cx, |view, _| {
            let outcome = view.tasks.outcome().expect("stopped waiting outcome");
            assert_eq!(outcome.tone, NoticeTone::Warning);
            assert_eq!(outcome.title, "Stopped waiting for uninstall");
            assert!(
                outcome.body.contains("may still be running"),
                "{}",
                outcome.body
            );
            assert!(
                outcome.body.contains("did not force-terminate it"),
                "{}",
                outcome.body
            );
        });
        assert!(!actions.calls().iter().any(|call| call.starts_with("scan:")));
    }

    #[gpui_kit::test]
    fn reboot_required_uninstall_keeps_reboot_banner_in_leftovers(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_execute_result(Ok(uninstall_result(
            ExitOutcome::SuccessRebootRequired,
            Some(3010),
        )));
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::Leftovers {
                reboot_required, ..
            }) => assert!(*reboot_required),
            _ => panic!("expected leftovers preview"),
        });
        cx.update(|window, _| {
            assert!(window.try_find("leftover-reboot-warning").is_some());
        });
    }

    #[gpui_kit::test]
    fn uninstall_and_cleanup_dialogs_fit_at_supported_scales(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        let handle = cx.windows()[0];
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                let card = window.find("modal-card").bounds();
                let confirm = window.find("uninstall-confirm").bounds();
                assert!(card.origin.x >= px(0.) && card.origin.y >= px(0.));
                assert!(
                    card.origin.x + card.size.width <= px(901.),
                    "modal overflows horizontally at {scale}"
                );
                assert!(
                    card.origin.y + card.size.height <= px(561.),
                    "modal overflows vertically at {scale}"
                );
                assert!(confirm.size.width > px(0.), "confirm visible at {scale}");
                assert!(confirm.origin.x + confirm.size.width <= px(901.));
                assert!(confirm.origin.y + confirm.size.height <= px(561.));
            });
        }
        cx.update(|window, cx| {
            window.click("uninstall-cancel", cx);
            window.render_frame(cx);
        });
        begin_uninstall(cx);
        run_uninstall(cx);
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                let preview = window.find("leftover-preview").bounds();
                let clean = window.find("clean-leftovers").bounds();
                assert!(preview.size.width > px(200.), "preview width at {scale}");
                assert!(preview.size.height > px(100.), "preview height at {scale}");
                assert!(clean.size.width > px(0.), "clean visible at {scale}");
                assert!(clean.origin.x + clean.size.width <= px(901.));
                assert!(clean.origin.y + clean.size.height <= px(561.));
            });
        }
        open_cleanup_confirm(cx);
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                let confirm = window.find("leftover-cleanup-confirm").bounds();
                assert!(confirm.size.width > px(0.), "cleanup confirm at {scale}");
                assert!(confirm.origin.x + confirm.size.width <= px(901.));
                assert!(confirm.origin.y + confirm.size.height <= px(561.));
            });
        }
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::CleanupConfirm { .. })));
        });
        cx.update(|window, cx| {
            window.click("leftover-cleanup-confirm", cx);
            window.render_frame(cx);
        });
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                let cancel = window.find("cleanup-progress-cancel").bounds();
                assert!(cancel.size.width > px(0.), "cleanup cancel at {scale}");
                assert!(cancel.origin.x + cancel.size.width <= px(901.));
                assert!(cancel.origin.y + cancel.size.height <= px(561.));
            });
        }
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn scan_dialog_fits_at_supported_scales(cx: &mut TestAppContext) {
        let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("scan-uninstalled", cx);
            window.render_frame(cx);
        });
        let handle = cx.windows()[0];
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                let card = window.find("modal-card").bounds();
                let input = window.find("scan-target-input").bounds();
                let start = window.find("scan-dialog-start").bounds();
                assert!(card.origin.x >= px(0.) && card.origin.y >= px(0.));
                assert!(
                    card.origin.x + card.size.width <= px(901.),
                    "scan dialog overflows horizontally at {scale}"
                );
                assert!(
                    card.origin.y + card.size.height <= px(561.),
                    "scan dialog overflows vertically at {scale}"
                );
                assert!(input.size.width > px(0.), "scan input visible at {scale}");
                assert!(start.size.width > px(0.), "scan button visible at {scale}");
                assert!(start.origin.x + start.size.width <= px(901.));
                assert!(start.origin.y + start.size.height <= px(561.));
            });
        }
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::ScanInput { .. })));
        });
    }

    #[gpui_kit::test]
    fn global_leftover_preview_scrolls_with_long_results(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let report = LeftoverReport {
            app_id: unis_core::GLOBAL_SCAN_APP_ID.to_string(),
            app_name: unis_core::GLOBAL_SCAN_APP_NAME.to_string(),
            items: (0..30)
                .map(|index| ClassifiedLeftover {
                    candidate: LeftoverCandidate {
                        target: LeftoverTarget::FileSystem(PathBuf::from(format!(
                            r"C:\Program Files\OldApp{index}"
                        ))),
                        source: LeftoverSource::InstallLocation,
                        ownership: OwnershipEvidence::NameMatch,
                        path_facts: Some(PathFacts::default()),
                    },
                    classification: LeftoverClass::NeedsReview,
                    reason: LeftoverReason::NameMatchRequiresReview,
                    observed_size_bytes: Some(1024),
                })
                .collect(),
            diff: None,
        };
        actions.set_scan_result(Ok(LeftoverPreviewSession::from_report(&report)));
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let handle = cx.windows()[0];
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.click("scan-uninstalled", cx);
            window.render_frame(cx);
        });
        cx.update(|window, cx| {
            window.scroll(
                "modal-scroll-body",
                ScrollDelta::Pixels(point(px(0.), px(-600.))),
                cx,
            );
            window.render_frame(cx);
        });
        cx.update(|window, cx| {
            window.click("scan-global", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let (initial_range, total_rows) = view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers { view: preview, .. }) => {
                let preview = preview.read(cx);
                (
                    preview.visible_row_range(),
                    preview.session().preview().items.len() + 1,
                )
            }
            _ => panic!("expected the global review"),
        });
        assert!(
            !initial_range.is_empty() && initial_range.end - initial_range.start < 32,
            "only the visible rows are built for a long review: {initial_range:?}"
        );
        cx.update(|window, cx| {
            let card = window.find("modal-card").bounds();
            let body = window.find("leftover-modal-body").bounds();
            let host = window.find("leftover-preview-host").bounds();
            let preview = window.find("leftover-preview").bounds();
            let row0 = window.find("leftover-row-0").bounds();
            assert!(
                preview.size.height <= card.size.height,
                "long global results must stay constrained inside the dialog: {preview:?} vs {card:?}"
            );
            assert!(
                host.origin.y + host.size.height <= body.origin.y + body.size.height + px(1.),
                "preview host stays inside the modal body: {host:?} vs {body:?}"
            );
            assert!(row0.size.height > px(0.), "first result row is rendered");
            window.scroll(
                "leftover-preview-list-frame",
                ScrollDelta::Pixels(point(px(0.), px(-800.))),
                cx,
            );
            window.render_frame(cx);
        });
        settle_scroll(cx);
        let (scrolled_range, first_visible) = view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers { view: preview, .. }) => {
                let preview = preview.read(cx);
                assert!(
                    preview.scroll_top() > px(0.),
                    "the virtual list scrolls through long results"
                );
                (
                    preview.visible_row_range(),
                    preview.first_visible_item().expect("visible item"),
                )
            }
            _ => panic!("expected the global review"),
        });
        assert!(
            scrolled_range.start > initial_range.start,
            "scrolling advances the rendered window: {initial_range:?} -> {scrolled_range:?}"
        );
        assert!(first_visible > 0);
        assert!(scrolled_range.end < total_rows);
        cx.update(|window, _| {
            assert!(window.try_find("leftover-row-0").is_none());
            assert!(
                window
                    .try_find(format!("leftover-row-{first_visible}"))
                    .is_some(),
                "the rows scrolled into view are rendered"
            );
        });
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::Leftovers { .. })));
        });
    }

    #[gpui_kit::test]
    fn backups_modal_lists_and_restores_with_conflict_confirmation(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let manifest = cleanup_manifest();
        actions.set_restore_plan_result(Ok(RestorePlan {
            manifest: manifest.clone(),
            items: vec![RestorePlanItem {
                target: LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso")),
                exists: true,
            }],
        }));
        actions.set_restore_result(Ok(RestoreReport {
            backup_id: manifest.id.clone(),
            restored_count: 1,
            overwritten_count: 1,
        }));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert_eq!(view.backups.items.as_ref().map(Vec::len), Some(2));
        });
        cx.update(|window, cx| {
            window.click("open-backups", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::Backups { .. })));
        });
        cx.update(|window, _| {
            assert!(window.try_find("backup-row-0").is_some());
            assert!(window.try_find("backup-restore-0").is_some());
            assert!(window.try_find("backup-delete-0").is_some());
            assert!(window.try_find("backup-restore-1").is_some());
        });

        cx.update(|window, cx| {
            window.click("backup-restore-0", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::RestoreConfirm {
                plan, overwrite, ..
            }) => {
                assert!(!overwrite);
                assert_eq!(plan.conflict_count(), 1);
            }
            _ => panic!("expected restore confirmation"),
        });
        cx.update(|window, _| {
            assert!(window.try_find("restore-conflict-warning").is_some());
        });
        cx.update(|window, cx| {
            window.click("restore-confirm", cx);
        });
        cx.run_until_parked();
        assert!(
            !actions
                .calls()
                .iter()
                .any(|call| call.starts_with("restore:"))
        );

        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("restore-overwrite", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::RestoreConfirm { overwrite, .. }) => assert!(*overwrite),
            _ => panic!("expected restore confirmation"),
        });
        cx.update(|window, cx| {
            window.click("restore-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let outcome = view.tasks.outcome().expect("restore outcome on TaskBoard");
            assert_eq!(outcome.tone, NoticeTone::Success);
            assert_eq!(outcome.title, "Restore complete");
            assert!(
                outcome.body.contains("overwrote 1"),
                "body: {}",
                outcome.body
            );
        });
        assert!(
            actions
                .calls()
                .contains(&"prepare_restore:1700000000-contoso".to_string())
        );
        assert!(
            actions
                .calls()
                .contains(&"restore:1700000000-contoso:true".to_string())
        );
    }

    #[gpui_kit::test]
    fn backups_without_conflicts_restore_directly(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("open-backups", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("backup-restore-0", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            assert!(window.try_find("restore-conflict-warning").is_none());
            assert!(window.try_find("restore-overwrite").is_none());
        });
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::RestoreConfirm { overwrite, .. }) => assert!(!overwrite),
            _ => panic!("expected restore confirmation"),
        });
        cx.update(|window, cx| {
            window.click("restore-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let outcome = view.tasks.outcome().expect("restore outcome on TaskBoard");
            assert_eq!(outcome.tone, NoticeTone::Success);
        });
        assert!(
            actions
                .calls()
                .contains(&"restore:1700000000-contoso:false".to_string())
        );
    }

    #[gpui_kit::test]
    fn deleting_backup_confirms_and_reports_failure(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_delete_result(Err("Contoso backup is locked".to_string()));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("open-backups", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("backup-delete-0", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(matches!(
                view.modal,
                Some(Modal::DeleteBackupConfirm { .. })
            ));
        });
        cx.update(|window, cx| {
            window.click("delete-backup-back", cx);
            window.render_frame(cx);
            window.click("backup-delete-0", cx);
            window.render_frame(cx);
            window.click("delete-backup-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::Backups { error: Some(error) }) => {
                assert!(error.contains("Contoso backup is locked"), "error: {error}");
            }
            _ => panic!("expected backups modal with error"),
        });
        cx.update(|window, _| {
            assert!(window.try_find("backups-error-banner").is_some());
        });
        assert!(
            actions
                .calls()
                .contains(&"delete:1700000000-contoso".to_string())
        );

        actions.set_delete_result(Ok(()));
        cx.update(|window, cx| {
            window.click("backup-delete-1", cx);
            window.render_frame(cx);
            window.click("delete-backup-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            let outcome = view.tasks.outcome().expect("delete outcome on TaskBoard");
            assert_eq!(outcome.tone, NoticeTone::Success);
            assert_eq!(outcome.title, "Backup deleted");
        });
        assert!(
            actions
                .calls()
                .contains(&"delete:1700000100-fabrikam".to_string())
        );
    }

    fn history_reboot_pending_kind(timestamp: u64) -> HistoryKind {
        let app = app("registry:hkcu:64:Contoso", "Contoso Editor");
        let mut result = uninstall_result(ExitOutcome::SuccessRebootRequired, Some(3010));
        result.app_id = app.id.clone();
        let mut receipt = UninstallReceipt::after_vendor(&app, &result, Some(&[]), Some(false));
        receipt.verification = UninstallVerification {
            state: RemovalState::RebootPending,
            registration_present: Some(true),
            installation_present: Some(true),
        };
        let _ = timestamp;
        HistoryKind::Uninstall {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            receipt: Some(receipt),
            error: None,
            rechecked_at: None,
        }
    }

    fn history_backend_with_entries(entries: Vec<(u64, HistoryKind)>) -> Arc<MemoryHistoryBackend> {
        let mut history = OperationHistory::default();
        for (timestamp, kind) in entries.into_iter().rev() {
            history.push(timestamp, kind);
        }
        Arc::new(MemoryHistoryBackend::new(HistoryRefresh {
            history,
            utc_offset_seconds: 8 * 3_600,
            rechecked: 0,
        }))
    }

    #[gpui_kit::test]
    fn history_page_lists_outcomes_and_marks_restorable_cleanups(cx: &mut TestAppContext) {
        let backend = history_backend_with_entries(vec![
            (1_700_000_100, history_reboot_pending_kind(1_700_000_100)),
            (
                1_700_000_200,
                HistoryKind::Cleanup {
                    app_name: Some("Contoso Editor".to_string()),
                    backup_id: Some("1700000000-contoso".to_string()),
                    quarantined_targets: 2,
                    permanently_deleted_targets: 0,
                    skipped_targets: 1,
                    cancelled: false,
                    rolled_back: false,
                },
            ),
            (
                1_700_000_300,
                HistoryKind::Uninstall {
                    app_id: "contoso".to_string(),
                    app_name: "Contoso Editor".to_string(),
                    receipt: None,
                    error: Some("access denied".to_string()),
                    rechecked_at: None,
                },
            ),
        ]);
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_history(
            cx,
            FakeSource::ok(fixture_apps()),
            actions,
            Locale::En,
            backend,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.simulate_keystrokes("ctrl-5");
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert_eq!(view.page, super::InventoryPage::History);
            assert!(view.history.loaded);
            assert_eq!(view.history.history.entries.len(), 3);
        });
        cx.update(|window, _| {
            assert!(window.try_find("history-entry-0").is_some());
            assert!(window.try_find("history-entry-1").is_some());
            assert!(window.try_find("history-entry-2").is_some());
            assert!(window.try_find("history-restore-1").is_some());
            assert!(window.try_find("history-restore-0").is_none());
            assert!(window.try_find("history-restore-2").is_none());
            assert!(window.try_find("history-reboot-hint").is_some());
        });
    }

    #[gpui_kit::test]
    fn history_restore_selection_only_restores_checked_items(cx: &mut TestAppContext) {
        let manifest = cleanup_manifest();
        let first = LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso"));
        let second = LeftoverTarget::FileSystem(PathBuf::from(r"C:\ProgramData\Contoso"));
        let actions = Arc::new(FakeActions::new());
        actions.set_restore_plan_result(Ok(RestorePlan {
            manifest: manifest.clone(),
            items: vec![
                RestorePlanItem {
                    target: first.clone(),
                    exists: false,
                },
                RestorePlanItem {
                    target: second.clone(),
                    exists: false,
                },
            ],
        }));
        actions.set_restore_result(Ok(RestoreReport {
            backup_id: manifest.id.clone(),
            restored_count: 2,
            overwritten_count: 0,
        }));
        let backend = history_backend_with_entries(vec![(
            1_700_000_100,
            HistoryKind::Cleanup {
                app_name: Some("Contoso Editor".to_string()),
                backup_id: Some(manifest.id.clone()),
                quarantined_targets: 2,
                permanently_deleted_targets: 0,
                skipped_targets: 0,
                cancelled: false,
                rolled_back: false,
            },
        )]);
        let (view, cx) = open_view_with_history(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
            backend.clone(),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.simulate_keystrokes("ctrl-5");
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("history-restore-0", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(matches!(
                view.modal,
                Some(Modal::RestoreConfirm {
                    origin: super::RestoreOrigin::History,
                    ..
                })
            ));
        });
        cx.update(|window, cx| {
            window.click("restore-item-check-1", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::RestoreConfirm { selected, .. }) => {
                assert_eq!(selected, &vec![true, false]);
            }
            _ => panic!("expected restore confirmation"),
        });
        cx.update(|window, cx| {
            window.click("restore-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let calls = actions.restore_selected_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, manifest.id);
        assert_eq!(calls[0].1, vec![r"C:\Program Files\Contoso".to_string()]);
        assert!(!calls[0].2);
        assert!(
            !actions
                .calls()
                .iter()
                .any(|call| call.starts_with("restore:")),
            "a partial selection must not restore the whole backup"
        );
        let recorded = backend.recorded();
        assert_eq!(recorded.len(), 1);
        assert!(matches!(
            &recorded[0],
            HistoryKind::Restore {
                restored_targets: 1,
                overwritten_targets: 0,
                selected: true,
                ..
            }
        ));
    }

    #[gpui_kit::test]
    fn history_records_uninstall_and_cleanup_outcomes(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let backend = Arc::new(MemoryHistoryBackend::empty());
        let (view, cx) = open_view_with_history(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
            backend.clone(),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        open_cleanup_confirm(cx);
        cx.update(|window, cx| {
            window.click("leftover-cleanup-confirm", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let recorded = backend.recorded();
        assert_eq!(recorded.len(), 2);
        assert!(matches!(&recorded[0], HistoryKind::Uninstall { .. }));
        assert!(matches!(
            &recorded[1],
            HistoryKind::Cleanup {
                quarantined_targets: 1,
                skipped_targets: 0,
                cancelled: false,
                ..
            }
        ));
        view.read_with(cx, |view, _| {
            assert_eq!(view.history.history.entries.len(), 2);
            assert!(view.history.save_error.is_none());
        });
    }

    #[gpui_kit::test]
    fn history_load_error_offers_retry(cx: &mut TestAppContext) {
        let backend = Arc::new(MemoryHistoryBackend::failing_load("disk unreadable"));
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_history(
            cx,
            FakeSource::ok(fixture_apps()),
            actions,
            Locale::En,
            backend,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.simulate_keystrokes("ctrl-5");
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(!view.history.loaded);
            assert_eq!(view.history.error.as_deref(), Some("disk unreadable"));
        });
        cx.update(|window, _| {
            assert!(window.try_find("history-error").is_some());
            assert!(window.try_find("history-retry").is_some());
        });
    }

    #[gpui_kit::test]
    fn backups_load_error_offers_retry_and_empty_state(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_backups_result(Err("quarantine unreadable".to_string()));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("open-backups", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.backups.items.is_none());
            assert_eq!(view.backups.error.as_deref(), Some("quarantine unreadable"));
        });
        cx.update(|window, _| {
            assert!(window.try_find("backups-error").is_some());
            assert!(window.try_find("backups-retry").is_some());
        });

        actions.set_backups_result(Ok(Vec::new()));
        cx.update(|window, cx| {
            window.click("backups-retry", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert_eq!(view.backups.items.as_ref().map(Vec::len), Some(0));
            assert!(view.backups.error.is_none());
        });
        cx.update(|window, _| {
            assert!(window.try_find("backups-empty").is_some());
        });
    }

    #[gpui_kit::test]
    fn backups_and_restore_dialogs_fit_at_supported_scales(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::ZhCn);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("open-backups", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let handle = cx.windows()[0];
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                let card = window.find("modal-card").bounds();
                let restore = window.find("backup-restore-0").bounds();
                let delete = window.find("backup-delete-0").bounds();
                assert!(card.origin.x >= px(0.) && card.origin.y >= px(0.));
                assert!(card.origin.x + card.size.width <= px(901.));
                assert!(card.origin.y + card.size.height <= px(561.));
                assert!(restore.size.width > px(0.), "restore visible at {scale}");
                assert!(delete.size.width > px(0.), "delete visible at {scale}");
                assert!(restore.origin.x + restore.size.width <= px(901.));
                assert!(delete.origin.x + delete.size.width <= px(901.));
            });
        }
        cx.update(|window, cx| {
            window.click("backup-restore-0", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                let confirm = window.find("restore-confirm").bounds();
                let card = window.find("modal-card").bounds();
                assert!(card.origin.x + card.size.width <= px(901.));
                assert!(card.origin.y + card.size.height <= px(561.));
                assert!(confirm.size.width > px(0.), "confirm visible at {scale}");
                assert!(confirm.origin.x + confirm.size.width <= px(901.));
                assert!(confirm.origin.y + confirm.size.height <= px(561.));
            });
        }
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::RestoreConfirm { .. })));
        });
    }

    #[gpui_kit::test]
    fn keyboard_opens_uninstall_with_delete_and_closes_with_escape(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        cx.simulate_keystrokes("delete");
        view.read_with(cx, |view, _| {
            assert!(
                view.modal.is_none(),
                "search focus must not trigger uninstall"
            );
        });
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(
                view.read(cx)
                    .table
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
            );
        });
        cx.simulate_keystrokes("delete");
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::UninstallConfirm { .. })));
        });
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            let view = view.read(cx);
            assert!(view.modal.is_none());
            assert!(view.search.read(cx).focus_handle(cx).is_focused(window));
        });
    }

    #[gpui_kit::test]
    fn closed_review_stays_available_with_selection_and_scroll(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let report = LeftoverReport {
            app_id: unis_core::GLOBAL_SCAN_APP_ID.to_string(),
            app_name: unis_core::GLOBAL_SCAN_APP_NAME.to_string(),
            items: (0..30)
                .map(|index| ClassifiedLeftover {
                    candidate: LeftoverCandidate {
                        target: LeftoverTarget::FileSystem(PathBuf::from(format!(
                            r"C:\Program Files\Contoso Archive {index}"
                        ))),
                        source: LeftoverSource::InstallLocation,
                        ownership: OwnershipEvidence::NameMatch,
                        path_facts: Some(PathFacts::default()),
                    },
                    classification: LeftoverClass::NeedsReview,
                    reason: LeftoverReason::NameMatchRequiresReview,
                    observed_size_bytes: Some(1024),
                })
                .collect(),
            diff: None,
        };
        actions.set_scan_result(Ok(LeftoverPreviewSession::from_report(&report)));
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let handle = cx.windows()[0];
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));

        open_scan_from_toolbar(cx);
        cx.update(|window, cx| {
            window.click("scan-global", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("leftover-item-0", cx);
            window.render_frame(cx);
            window.scroll(
                "leftover-preview-list-frame",
                ScrollDelta::Pixels(point(px(0.), px(-800.))),
                cx,
            );
            window.render_frame(cx);
        });
        settle_scroll(cx);
        let (review_id, saved_scroll, saved_range, saved_first_item) =
            view.read_with(cx, |view, cx| match &view.modal {
                Some(Modal::Leftovers { view: preview, .. }) => {
                    let review_id = preview.entity_id();
                    let preview = preview.read(cx);
                    assert_eq!(preview.session().summary().selected_count, 1);
                    (
                        review_id,
                        preview.scroll_top(),
                        preview.visible_row_range(),
                        preview.first_visible_item().expect("visible item"),
                    )
                }
                _ => panic!("expected the global review"),
            });
        assert!(
            saved_scroll > px(0.),
            "the review should be scrolled before it is hidden"
        );
        assert!(saved_range.start > 0, "the first rows scrolled out of view");
        assert!(saved_first_item > 0);
        cx.update(|window, _| {
            assert!(window.try_find("leftover-row-0").is_none());
            assert!(
                window
                    .try_find(format!("leftover-item-{saved_first_item}"))
                    .is_some()
            );
        });

        close_leftover_preview(cx);
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| {
            assert!(view.modal.is_none());
            assert!(!view.tasks.has_bar());
            let review = view.detached_review.as_ref().expect("detached review");
            assert_eq!(review.view.entity_id(), review_id);
            let preview = review.view.read(cx);
            assert_eq!(preview.session().summary().selected_count, 1);
            assert_eq!(preview.scroll_top(), saved_scroll);
        });
        cx.update(|window, _| {
            assert!(window.try_find("review-strip").is_some());
            assert!(window.try_find("task-strip").is_none());
        });

        cx.update(|window, cx| {
            window.click("review-resume", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers { view: preview, .. }) => {
                assert_eq!(preview.entity_id(), review_id);
                let preview = preview.read(cx);
                assert_eq!(preview.session().summary().selected_count, 1);
                assert_eq!(preview.scroll_top(), saved_scroll);
                assert_eq!(preview.visible_row_range(), saved_range);
                assert_eq!(preview.first_visible_item(), Some(saved_first_item));
            }
            _ => panic!("expected the same review to resume"),
        });
        cx.update(|window, _| {
            assert!(window.try_find("leftover-row-0").is_none());
            assert!(
                window
                    .try_find(format!("leftover-item-{saved_first_item}"))
                    .is_some(),
                "resuming a review keeps its scroll position"
            );
        });

        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            assert!(view.detached_review.is_some());
        });
        cx.update(|window, cx| {
            assert!(window.try_find("review-strip").is_some());
            window.click("review-discard", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| assert!(view.detached_review.is_none()));
        cx.update(|window, _| assert!(window.try_find("review-strip").is_none()));
    }

    #[gpui_kit::test]
    fn large_global_review_stays_virtualized_and_reopens_from_view_last_results(
        cx: &mut TestAppContext,
    ) {
        const ITEM_COUNT: usize = 7_700;
        let actions = Arc::new(FakeActions::new());
        let report = LeftoverReport {
            app_id: unis_core::GLOBAL_SCAN_APP_ID.to_string(),
            app_name: unis_core::GLOBAL_SCAN_APP_NAME.to_string(),
            items: (0..ITEM_COUNT)
                .map(|index| ClassifiedLeftover {
                    candidate: LeftoverCandidate {
                        target: LeftoverTarget::RegistryKey(RegistryKeyRef::new(
                            RegistryHive::CurrentUser,
                            RegistryView::Registry64,
                            format!(r"Software\Contoso\Leftovers\Item{index:05}"),
                        )),
                        source: LeftoverSource::SoftwareRegistryKey,
                        ownership: OwnershipEvidence::NameMatch,
                        path_facts: Some(PathFacts::default()),
                    },
                    classification: LeftoverClass::NeedsReview,
                    reason: LeftoverReason::NameMatchRequiresReview,
                    observed_size_bytes: None,
                })
                .collect(),
            diff: None,
        };
        actions.set_scan_result(Ok(LeftoverPreviewSession::from_report(&report)));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let handle = cx.windows()[0];
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));

        open_scan_from_toolbar(cx);
        cx.update(|window, cx| {
            window.click("scan-global", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        let (review_id, first_range) = view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers { view: preview, .. }) => {
                let review_id = preview.entity_id();
                let preview = preview.read(cx);
                assert_eq!(preview.counts().needs_review, ITEM_COUNT);
                assert_eq!(preview.summary().selected_count, 0);
                (review_id, preview.visible_row_range())
            }
            _ => panic!("expected the global review"),
        });
        assert_eq!(first_range.start, 0);
        assert!(
            first_range.end - first_range.start < 32,
            "a large review builds only a bounded window of rows: {first_range:?}"
        );
        cx.update(|window, _| {
            assert!(window.try_find("leftover-row-0").is_some());
            assert!(window.try_find("leftover-row-5000").is_none());
        });

        cx.update(|window, cx| {
            window.click("leftover-item-0", cx);
            window.render_frame(cx);
            window.scroll(
                "leftover-preview-list-frame",
                ScrollDelta::Pixels(point(px(0.), px(-5_000.))),
                cx,
            );
            window.render_frame(cx);
        });
        settle_scroll(cx);
        let (scrolled_range, visible_item) = view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers { view: preview, .. }) => {
                let preview = preview.read(cx);
                assert!(preview.scroll_top() > px(4_500.));
                assert_eq!(preview.summary().selected_count, 1);
                let items = preview.visible_items();
                assert!(items.len() >= 2, "several rows fit in the viewport");
                (preview.visible_row_range(), items[items.len() / 2])
            }
            _ => panic!("expected the global review"),
        });
        assert!(visible_item > 0);
        assert!(scrolled_range.start > first_range.start);
        cx.update(|window, cx| {
            assert!(window.try_find("leftover-row-0").is_none());
            window.click(format!("leftover-item-{visible_item}"), cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers { view: preview, .. }) => {
                assert_eq!(preview.read(cx).summary().selected_count, 2);
            }
            _ => panic!("expected the global review"),
        });

        cx.update(|window, cx| {
            window.scroll(
                "leftover-preview-list-frame",
                ScrollDelta::Pixels(point(px(0.), px(-1_000_000.))),
                cx,
            );
            window.render_frame(cx);
        });
        settle_scroll(cx);
        let (last_range, last_scroll) = view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers { view: preview, .. }) => {
                let preview = preview.read(cx);
                (preview.visible_row_range(), preview.scroll_top())
            }
            _ => panic!("expected the global review"),
        });
        assert_eq!(last_range.end, ITEM_COUNT + 2);
        assert!(last_range.end - last_range.start < 32);
        cx.update(|window, _| {
            assert!(
                window
                    .try_find(format!("leftover-item-{}", ITEM_COUNT - 1))
                    .is_some()
            );
        });

        close_leftover_preview(cx);
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            assert!(window.try_find("review-strip").is_some());
        });

        open_scan_from_toolbar(cx);
        cx.update(|window, _| {
            assert_eq!(
                window.find("scan-global").label(),
                Some("View last results")
            );
        });
        cx.update(|window, cx| {
            window.click("scan-global", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            scan_global_calls(&actions),
            1,
            "reopening the cached global result must not scan again"
        );

        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers { view: preview, .. }) => {
                assert_eq!(preview.entity_id(), review_id);
                let preview = preview.read(cx);
                assert_eq!(preview.summary().selected_count, 2);
                assert_eq!(preview.scroll_top(), last_scroll);
                assert_eq!(preview.visible_row_range(), last_range);
            }
            _ => panic!("expected the cached review to reopen"),
        });
        cx.update(|window, _| {
            assert!(window.try_find("leftover-row-0").is_none());
            assert!(
                window
                    .try_find(format!("leftover-item-{}", ITEM_COUNT - 1))
                    .is_some()
            );
        });
    }

    #[gpui_kit::test]
    fn hiding_and_restoring_a_task_preserves_focus_and_disclosure(cx: &mut TestAppContext) {
        let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
        cx.run_until_parked();
        let start = cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                let start = view.tasks.start(
                    "Scanning this PC for leftovers…".to_string(),
                    TaskStage::Scan(LeftoverScanProgress::default()),
                );
                view.tasks.toggle_details();
                cx.notify();
                start
            })
        });
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.task_focus.focus(window, cx));
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(view.tasks.details_open());
            assert!(view.tasks.dock_visible());
        });

        cx.update(|window, cx| {
            window.click("task-hide", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(view.tasks.strip_visible());
            assert!(view.tasks.details_open());
        });
        cx.update(|window, cx| {
            assert!(
                view.read(cx)
                    .search
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
            );
            assert!(window.try_find("task-strip").is_some());
        });

        cx.update(|window, cx| {
            window.click("task-strip-view", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(view.tasks.dock_visible());
            assert!(view.tasks.details_open());
        });
        cx.update(|window, cx| {
            assert!(view.read(cx).task_focus.is_focused(window));
            assert!(window.try_find("task-details").is_some());
        });

        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| assert!(view.tasks.strip_visible()));
        cx.update(|window, cx| {
            assert!(
                view.read(cx)
                    .search
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
            );
        });

        cx.update(|window, cx| {
            window.click("task-strip-view", cx);
            window.render_frame(cx);
        });
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                assert!(
                    view.tasks.finish_with_outcome(
                        start.id,
                        TaskOutcome::new(
                            NoticeTone::Info,
                            "Scan complete",
                            "Contoso results are ready"
                        )
                        .with_backups(),
                    )
                );
                cx.notify();
            });
        });
        cx.update(|window, cx| window.render_frame(cx));
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.tasks.outcome().is_none());
            assert!(!view.tasks.has_bar());
        });
        cx.update(|window, cx| {
            assert!(
                view.read(cx)
                    .search
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
            );
        });
    }

    #[gpui_kit::test]
    fn task_bar_reflows_between_dock_and_strip_with_full_motion(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
            motion: MotionPreference::Full,
            ..UiSettings::default()
        }));
        let appearance = SharedAppearanceSource::new(supported_mica_system());
        let (view, cx) = open_view_with_appearance(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend,
            appearance,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.tasks.start(
                    "Scanning this PC for leftovers…".to_string(),
                    TaskStage::Scan(LeftoverScanProgress::default()),
                );
                cx.notify();
            });
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("task-bar").bounds().size.height,
                metrics::TASK_DOCK_HEIGHT
            );
            window.click("task-hide", cx);
            window.render_frame(cx);
            assert_eq!(
                window.find("task-bar").bounds().size.height,
                metrics::TASK_DOCK_HEIGHT
            );
        });
        cx.executor().advance_clock(Duration::from_millis(90));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let height = window.find("task-bar").bounds().size.height;
            assert!(height < metrics::TASK_DOCK_HEIGHT);
            assert!(height > metrics::TASK_STRIP_HEIGHT);
        });
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("task-bar").bounds().size.height,
                metrics::TASK_STRIP_HEIGHT
            );
            window.click("task-strip-view", cx);
            window.render_frame(cx);
            assert_eq!(
                window.find("task-bar").bounds().size.height,
                metrics::TASK_STRIP_HEIGHT
            );
        });
        cx.executor().advance_clock(Duration::from_millis(90));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let height = window.find("task-bar").bounds().size.height;
            assert!(height > metrics::TASK_STRIP_HEIGHT);
            assert!(height < metrics::TASK_DOCK_HEIGHT);
        });
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("task-bar").bounds().size.height,
                metrics::TASK_DOCK_HEIGHT
            );
            assert!(view.read(cx).task_focus.is_focused(window));
        });
    }

    #[gpui_kit::test]
    fn reduced_motion_switches_task_bar_geometry_immediately(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
            motion: MotionPreference::Reduced,
            ..UiSettings::default()
        }));
        let appearance = SharedAppearanceSource::new(supported_mica_system());
        let (view, cx) = open_view_with_appearance(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend,
            appearance,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.tasks.start(
                    "Scanning this PC for leftovers…".to_string(),
                    TaskStage::Scan(LeftoverScanProgress::default()),
                );
                cx.notify();
            });
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("task-hide", cx);
            window.render_frame(cx);
            assert_eq!(
                window.find("task-bar").bounds().size.height,
                metrics::TASK_STRIP_HEIGHT
            );
        });
    }

    #[gpui_kit::test]
    fn hidden_cleanup_rescan_returns_a_continue_decision_without_reopening_a_modal(
        cx: &mut TestAppContext,
    ) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        begin_uninstall(cx);
        run_uninstall(cx);
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::Leftovers { .. })));
        });

        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                let Some(Modal::Leftovers {
                    view: review,
                    app_name,
                    reboot_required,
                    rescan,
                    ..
                }) = view.modal.take()
                else {
                    panic!("expected the leftover review");
                };
                view.detach_review(
                    review.clone(),
                    app_name.clone(),
                    reboot_required,
                    rescan.clone(),
                    ReviewFreshness::CachedOrStale,
                    CleanupState::Idle,
                    cx,
                );
                let start = view.tasks.start(
                    "Refreshing leftovers…".to_string(),
                    TaskStage::Scan(LeftoverScanProgress::default()),
                );
                assert!(view.tasks.hide(), "the user left the task view");
                assert!(view.tasks.finish(start.id));
                view.finish_cleanup_rescan(
                    Ok(leftover_session()),
                    review,
                    app_name,
                    reboot_required,
                    rescan,
                    cx,
                );
            });
        });
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(
                view.modal.is_none(),
                "a hidden task must not reopen a modal"
            );
            let outcome = view.tasks.outcome().expect("cleanup decision outcome");
            assert_eq!(outcome.action, Some(TaskOutcomeAction::ContinueCleanup));
            assert!(view.detached_review.is_some());
        });
        cx.update(|window, cx| {
            assert!(window.try_find("task-outcome-continue").is_some());
            window.click("task-outcome-continue", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::CleanupConfirm { .. })));
        });
        assert!(
            !actions
                .calls()
                .iter()
                .any(|call| call == "clean" || call == "clean_permanent")
        );
    }

    #[gpui_kit::test]
    fn task_outcome_fits_long_copy_at_supported_scales_themes_and_languages(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let handle = cx.windows()[0];
        let mut current_locale = Locale::En;

        for dark in [false, true] {
            if dark {
                cx.update(|window, cx| {
                    window.click("theme-toggle", cx);
                    window.render_frame(cx);
                });
                cx.update(|_, cx| assert!(cx.theme().is_dark()));
            }
            for locale in [Locale::En, Locale::ZhCn] {
                if current_locale != locale {
                    cx.update(|window, cx| {
                        window.click("language-toggle", cx);
                        window.render_frame(cx);
                    });
                    current_locale = locale;
                }
                let strings = locale.strings();
                let body = match locale {
                    Locale::En => {
                        "unis checked Contoso Archive, Fabrikam Viewer, Northwind Notes, \
                         Tailspin Tools, and Woodgrove Photos. "
                            .repeat(8)
                    }
                    Locale::ZhCn | Locale::ZhTw => {
                        "unis 检查了 Contoso 归档、Fabrikam 阅读器、Northwind 笔记和 Tailspin 工具中的待确认项目。"
                            .repeat(8)
                    }
                };
                cx.update(|window, cx| {
                    view.update(cx, |view, cx| {
                        view.tasks.show_outcome(
                            TaskOutcome::new(
                                NoticeTone::Warning,
                                format!(
                                    "{} · Contoso Archive",
                                    strings.leftover_cleanup_confirm_title
                                ),
                                body.clone(),
                            )
                            .with_backups(),
                        );
                        view.task_focus.focus(window, cx);
                        cx.notify();
                    });
                    window.render_frame(cx);
                });
                for scale in [1.0_f32, 1.25, 1.5, 2.0] {
                    cx.simulate_window_scale_factor_change(handle, scale);
                    cx.simulate_window_resize(handle, size(px(900.), px(560.)));
                    cx.update(|window, cx| {
                        window.render_frame(cx);
                        window.scroll(
                            "task-outcome",
                            ScrollDelta::Pixels(point(px(0.), px(-2_000.))),
                            cx,
                        );
                        window.render_frame(cx);
                        let outcome = window.find("task-outcome").bounds();
                        let action = window.find("task-outcome-backups").bounds();
                        let dismiss = window.find("task-outcome-dismiss").bounds();
                        assert!(outcome.origin.x >= px(0.) && outcome.origin.y >= px(0.));
                        assert!(outcome.origin.x + outcome.size.width <= px(901.));
                        assert!(outcome.origin.y + outcome.size.height <= px(561.));
                        assert!(
                            action.size.width > px(0.),
                            "primary action visible at {scale}% in {locale:?}, dark={dark}"
                        );
                        assert!(action.origin.y >= outcome.origin.y - px(1.));
                        assert!(
                            action.origin.y + action.size.height
                                <= outcome.origin.y + outcome.size.height + px(1.),
                            "the outcome scroll reaches its primary action"
                        );
                        assert!(dismiss.size.width > px(0.));
                        assert_eq!(
                            window.find("task-outcome-backups").label(),
                            Some(strings.view_backups.as_str())
                        );
                    });
                }
            }
        }
    }

    #[gpui_kit::test]
    fn review_strip_fits_long_names_at_supported_scales_themes_and_languages(
        cx: &mut TestAppContext,
    ) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let handle = cx.windows()[0];
        open_scan_from_toolbar(cx);
        submit_manual_scan(
            cx,
            "Contoso Workspace Companion for Enterprise Teams and Shared Projects",
        );
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::Leftovers { .. })));
        });
        close_leftover_preview(cx);
        cx.update(|window, cx| window.render_frame(cx));

        for (index, locale) in [Locale::En, Locale::ZhCn].into_iter().enumerate() {
            if index > 0 {
                cx.update(|window, cx| {
                    window.click("language-toggle", cx);
                    window.render_frame(cx);
                });
            }
            let strings = locale.strings();
            for scale in [1.0_f32, 1.25, 1.5, 2.0] {
                cx.simulate_window_scale_factor_change(handle, scale);
                cx.simulate_window_resize(handle, size(px(900.), px(560.)));
                cx.update(|window, cx| {
                    window.render_frame(cx);
                    let strip = window.find("review-strip").bounds();
                    let resume = window.find("review-resume").bounds();
                    let discard = window.find("review-discard").bounds();
                    assert!(strip.origin.x >= px(0.) && strip.origin.y >= px(0.));
                    assert!(strip.origin.x + strip.size.width <= px(901.));
                    assert!(strip.origin.y + strip.size.height <= px(561.));
                    assert!(resume.size.width > px(0.));
                    assert!(discard.size.width > px(0.));
                    assert!(resume.origin.x + resume.size.width <= px(901.));
                    assert!(discard.origin.x + discard.size.width <= px(901.));
                    assert_eq!(
                        window.find("review-resume").label(),
                        Some(strings.review_resume_action.as_str())
                    );
                });
            }
        }
        cx.update(|window, cx| {
            window.click("theme-toggle", cx);
            window.render_frame(cx);
        });
        cx.update(|_, cx| assert!(cx.theme().is_dark()));
        view.read_with(cx, |view, _| {
            assert!(view.detached_review.is_some());
            assert!(view.modal.is_none());
        });
    }

    #[gpui_kit::test]
    fn installed_list_headers_and_values_stay_left_aligned(cx: &mut TestAppContext) {
        let table = AppTable::new(Locale::En);
        cx.update(|cx| {
            let columns: Vec<_> = (0..table.columns_count(cx))
                .map(|column| table.column(column, cx))
                .collect();
            assert_eq!(columns.len(), 5);
            assert_eq!(columns[3].key.as_ref(), "size");
            for column in columns {
                assert_eq!(
                    column.align,
                    TextAlign::Left,
                    "{} must keep its header and values anchored at the left edge",
                    column.key
                );
            }
        });
    }

    #[gpui_kit::test]
    fn dragging_column_dividers_adjusts_both_adjacent_columns(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let handle = cx.windows()[0];
        cx.simulate_window_resize(handle, size(px(1248.), px(799.)));
        cx.update(|window, cx| window.render_frame(cx));

        let widths = |view: &gpui_kit::Entity<InventoryView>,
                      cx: &mut gpui_kit::VisualTestContext| {
            view.read_with(cx, |view, cx| {
                std::array::from_fn(|column| view.table.read(cx).col_width(column).unwrap())
            })
        };
        let headers = |cx: &mut gpui_kit::VisualTestContext| -> [gpui_kit::Bounds<Pixels>; 5] {
            cx.update(|window, _| {
                std::array::from_fn(|column| window.find(("col-header", column)).bounds())
            })
        };
        let drag_edge =
            |cx: &mut gpui_kit::VisualTestContext, edge: gpui_kit::Bounds<Pixels>, delta: f32| {
                cx.update(|window, cx| {
                    window.drag(
                        point(edge.origin.x + edge.size.width, edge.origin.y + px(10.)),
                        point(
                            edge.origin.x + edge.size.width + px(delta),
                            edge.origin.y + px(10.),
                        ),
                        cx,
                    );
                });
                cx.run_until_parked();
                cx.update(|window, cx| window.render_frame(cx));
            };

        let before = widths(&view, cx);
        assert_eq!(before, [px(260.), px(180.), px(100.), px(92.), px(112.)]);

        let first_headers = headers(cx);
        drag_edge(cx, first_headers[2], 30.);
        let after_version_size = widths(&view, cx);
        assert_eq!(
            after_version_size,
            [px(260.), px(180.), px(120.), px(72.), px(112.)]
        );

        let second_headers = headers(cx);
        drag_edge(cx, second_headers[3], 30.);
        let after_size_date = widths(&view, cx);
        assert_eq!(
            after_size_date,
            [px(260.), px(180.), px(120.), px(96.), px(88.)]
        );
        assert_ne!(after_size_date[4], after_version_size[4]);

        view.read_with(cx, |view, _| {
            assert_eq!(
                view.settings.column_widths.to_array(),
                [260, 180, 120, 96, 88]
            );
        });

        cx.update(|window, cx| {
            window.click("language-toggle", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| assert_eq!(view.locale, Locale::ZhCn));
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(widths(&view, cx), after_size_date);
    }

    #[gpui_kit::test]
    fn divider_drag_moves_both_columns_before_release(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let handle = cx.windows()[0];
        cx.simulate_window_resize(handle, size(px(1248.), px(799.)));
        cx.update(|window, cx| window.render_frame(cx));

        let widths = |view: &gpui_kit::Entity<InventoryView>,
                      cx: &mut gpui_kit::VisualTestContext| {
            view.read_with(cx, |view, cx| {
                std::array::from_fn(|column| view.table.read(cx).col_width(column).unwrap())
            })
        };
        let edge = |cx: &mut gpui_kit::VisualTestContext, column: usize| {
            cx.update(|window, _| window.find(("col-header", column)).bounds())
        };
        let drag = |cx: &mut gpui_kit::VisualTestContext,
                    boundary: Pixels,
                    y: Pixels,
                    start_x: Pixels,
                    to_x: Pixels| {
            cx.update(|window, cx| {
                window.pointer_move(point(start_x, y), None, cx);
                window.pointer_down(point(start_x, y), MouseButton::Left, cx);
                let middle = start_x + (to_x - start_x) / 2.;
                window.pointer_move(point(middle, y), Some(MouseButton::Left), cx);
                window.pointer_move(point(to_x, y), Some(MouseButton::Left), cx);
            });
            boundary
        };

        assert_eq!(
            widths(&view, cx),
            [px(260.), px(180.), px(100.), px(92.), px(112.)]
        );
        let size_header = edge(cx, 3);
        let size_boundary = size_header.origin.x + size_header.size.width;
        let y = size_header.origin.y + px(10.);
        drag(cx, size_boundary, y, size_boundary, size_boundary + px(30.));
        assert_eq!(
            widths(&view, cx),
            [px(260.), px(180.), px(100.), px(116.), px(88.)],
            "Size and Install date follow the pointer while the button is held"
        );
        cx.update(|window, cx| {
            window.pointer_move(
                point(size_boundary + px(5.), y),
                Some(MouseButton::Left),
                cx,
            );
        });
        assert_eq!(
            widths(&view, cx),
            [px(260.), px(180.), px(100.), px(97.), px(107.)],
            "moving back restores both columns before release"
        );
        cx.update(|window, cx| {
            window.pointer_up(point(size_boundary + px(5.), y), MouseButton::Left, cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(
                view.settings.column_widths.to_array(),
                [260, 180, 100, 97, 107]
            );
        });

        view.update(cx, |view, cx| view.reset_column_widths(cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let version_header = edge(cx, 2);
        let version_boundary = version_header.origin.x + version_header.size.width;
        let y = version_header.origin.y + px(10.);
        drag(
            cx,
            version_boundary,
            y,
            version_boundary,
            version_boundary + px(20.),
        );
        assert_eq!(
            widths(&view, cx),
            [px(260.), px(180.), px(120.), px(72.), px(112.)],
            "Version and Size follow the pointer while the button is held"
        );
        cx.update(|window, cx| {
            window.pointer_up(point(version_boundary + px(20.), y), MouseButton::Left, cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(
                view.settings.column_widths.to_array(),
                [260, 180, 120, 72, 112]
            );
        });

        for offset in [px(-3.), px(0.), px(3.)] {
            view.update(cx, |view, cx| view.reset_column_widths(cx));
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));
            let header = edge(cx, 3);
            let start_x = header.origin.x + header.size.width + offset;
            let y = header.origin.y + px(10.);
            cx.update(|window, cx| {
                window.pointer_move(point(start_x, y), None, cx);
                window.pointer_down(point(start_x, y), MouseButton::Left, cx);
                window.pointer_move(point(start_x - px(5.), y), Some(MouseButton::Left), cx);
                window.pointer_move(point(start_x - px(10.), y), Some(MouseButton::Left), cx);
            });
            assert_eq!(
                widths(&view, cx),
                [px(260.), px(180.), px(100.), px(82.), px(122.)],
                "dragging left at offset {offset:?} shrinks Size and grows Install date live"
            );
            cx.update(|window, cx| {
                window.pointer_up(point(start_x - px(10.), y), MouseButton::Left, cx);
            });
            cx.run_until_parked();
        }
    }

    #[gpui_kit::test]
    fn divider_drag_stops_when_the_neighbor_reaches_its_minimum(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let handle = cx.windows()[0];
        cx.simulate_window_resize(handle, size(px(1248.), px(799.)));
        cx.update(|window, cx| window.render_frame(cx));

        let widths = |cx: &mut gpui_kit::VisualTestContext| {
            view.read_with(cx, |view, cx| {
                std::array::from_fn(|column| view.table.read(cx).col_width(column).unwrap())
            })
        };
        let drag_right = |cx: &mut gpui_kit::VisualTestContext, column: usize, distance: f32| {
            let header = cx.update(|window, _| window.find(("col-header", column)).bounds());
            let boundary = header.origin.x + header.size.width;
            let y = header.origin.y + px(10.);
            cx.update(|window, cx| {
                window.pointer_move(point(boundary, y), None, cx);
                window.pointer_down(point(boundary, y), MouseButton::Left, cx);
                let target = boundary + px(distance);
                window.pointer_move(
                    point(boundary + px(distance / 2.), y),
                    Some(MouseButton::Left),
                    cx,
                );
                window.pointer_move(point(target, y), Some(MouseButton::Left), cx);
            });
            point(boundary + px(distance), y)
        };

        let end = drag_right(cx, 3, 100.);
        assert_eq!(
            widths(cx),
            [px(260.), px(180.), px(100.), px(116.), px(88.)],
            "Size stops at 116 when Install date reaches its 88px minimum"
        );
        cx.update(|window, cx| window.pointer_up(end, MouseButton::Left, cx));
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(
                view.settings.column_widths.to_array(),
                [260, 180, 100, 116, 88]
            );
        });

        let end = drag_right(cx, 3, 40.);
        assert_eq!(
            widths(cx),
            [px(260.), px(180.), px(100.), px(116.), px(88.)],
            "dragging past the minimum does not grow Size into unused width"
        );
        cx.update(|window, cx| window.pointer_up(end, MouseButton::Left, cx));
        cx.run_until_parked();

        view.update(cx, |view, cx| view.reset_column_widths(cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let end = drag_right(cx, 2, 100.);
        assert_eq!(
            widths(cx),
            [px(260.), px(180.), px(120.), px(72.), px(112.)],
            "Version stops at 120 when Size reaches its 72px minimum"
        );
        cx.update(|window, cx| window.pointer_up(end, MouseButton::Left, cx));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn column_resize_keeps_unrelated_columns_across_locales_and_scales(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let handle = cx.windows()[0];

        for locale_round in 0..2 {
            if locale_round == 1 {
                cx.update(|window, cx| {
                    window.click("language-toggle", cx);
                    window.render_frame(cx);
                });
                cx.run_until_parked();
                view.read_with(cx, |view, _| assert_eq!(view.locale, Locale::ZhCn));
            }
            for scale in [1.0_f32, 1.25, 1.5, 2.0] {
                cx.simulate_window_scale_factor_change(handle, scale);
                cx.simulate_window_resize(handle, size(px(900.), px(560.)));
                cx.update(|_, cx| {
                    view.update(cx, |view, cx| view.reset_column_widths(cx));
                });
                cx.run_until_parked();
                cx.update(|window, cx| window.render_frame(cx));

                let widths = |cx: &mut gpui_kit::VisualTestContext| {
                    view.read_with(cx, |view, cx| {
                        std::array::from_fn(|column| view.table.read(cx).col_width(column).unwrap())
                    })
                };
                let before = widths(cx);
                assert_eq!(
                    before,
                    [px(198.), px(130.), px(83.), px(80.), px(97.)],
                    "fitted widths at {scale} in round {locale_round}"
                );

                let edge = cx.update(|window, _| window.find(("col-header", 0_usize)).bounds());
                cx.update(|window, cx| {
                    window.drag(
                        point(edge.origin.x + edge.size.width, edge.origin.y + px(10.)),
                        point(
                            edge.origin.x + edge.size.width + px(20.),
                            edge.origin.y + px(10.),
                        ),
                        cx,
                    );
                });
                cx.run_until_parked();
                cx.update(|window, cx| window.render_frame(cx));
                let after = widths(cx);
                assert_eq!(
                    after,
                    [px(218.), px(110.), px(83.), px(80.), px(97.)],
                    "resized widths at {scale} in round {locale_round}"
                );
            }
        }
    }

    #[gpui_kit::test]
    fn fitted_divider_drag_pairs_both_sides_at_every_scale(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let handle = cx.windows()[0];

        let widths = |cx: &mut gpui_kit::VisualTestContext| {
            view.read_with(cx, |view, cx| {
                std::array::from_fn(|column| view.table.read(cx).col_width(column).unwrap())
            })
        };

        for (index, scale) in [1.0_f32, 1.25, 1.5, 2.0].into_iter().enumerate() {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|_, cx| {
                view.update(cx, |view, cx| view.reset_column_widths(cx));
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));
            assert_eq!(
                widths(cx),
                [px(198.), px(130.), px(83.), px(80.), px(97.)],
                "fitted widths at {scale}"
            );

            let header = cx.update(|window, _| window.find(("col-header", 0_usize)).bounds());
            let offset = if index % 2 == 0 { px(-3.) } else { px(3.) };
            let from_x = header.origin.x + header.size.width + offset;
            let y = header.origin.y + px(10.);
            cx.update(|window, cx| {
                window.pointer_move(point(from_x, y), None, cx);
                window.pointer_down(point(from_x, y), MouseButton::Left, cx);
                window.pointer_move(point(from_x + px(10.), y), Some(MouseButton::Left), cx);
                window.pointer_move(point(from_x + px(20.), y), Some(MouseButton::Left), cx);
            });
            assert_eq!(
                widths(cx),
                [px(218.), px(110.), px(83.), px(80.), px(97.)],
                "fitted Name and Publisher follow the pointer at {scale}"
            );
            cx.update(|window, cx| {
                window.pointer_up(point(from_x + px(20.), y), MouseButton::Left, cx);
            });
            cx.run_until_parked();
            assert_eq!(
                widths(cx),
                [px(218.), px(110.), px(83.), px(80.), px(97.)],
                "fitted widths stay paired after release at {scale}"
            );
            view.read_with(cx, |view, _| {
                assert_ne!(view.settings.column_widths, ColumnWidths::default());
            });
        }
    }

    fn owner_window_fixture() -> OwnerWindow {
        OwnerWindow::new(
            "Contoso Notes",
            4242,
            Some(PathBuf::from(r"C:\Program Files\Contoso\contoso.exe")),
        )
    }

    fn owner_match_fixture() -> OwnerMatch {
        OwnerMatch {
            app_id: "contoso".to_string(),
            app_name: "Contoso Editor".to_string(),
            version: Some("2.4.1".to_string()),
            publisher: Some("Contoso Labs".to_string()),
            evidence: OwnershipEvidence::RegisteredInstallLocation,
            detail: r"C:\Program Files\Contoso".to_string(),
            install_location: Some(PathBuf::from(r"C:\Program Files\Contoso")),
        }
    }

    #[gpui_kit::test]
    fn ownership_lookup_matches_a_path_and_opens_uninstall(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_owner_path_lookup(Ok(OwnershipLookup {
            observation: OwnerObservation::path(r"C:\Program Files\Contoso\contoso.exe", false),
            matches: vec![owner_match_fixture()],
            orphan_name: Some("Contoso".to_string()),
            system_host: false,
        }));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("find-owner", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::OwnershipLookup { .. })));
        });
        cx.simulate_input(r"C:\Program Files\Contoso\contoso.exe");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::OwnershipResult { .. })));
        });
        cx.update(|window, _| {
            assert!(window.try_find("owner-match-0").is_some());
            assert!(window.try_find("owner-match-uninstall-0").is_some());
            assert!(window.try_find("owner-orphan").is_none());
        });
        cx.update(|window, cx| {
            window.click("owner-match-uninstall-0", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(matches!(
                &view.modal,
                Some(Modal::UninstallConfirm { app, .. }) if app.id == "contoso"
            ));
        });
        assert!(
            actions
                .calls()
                .iter()
                .any(|call| call == r"owner_path:C:\Program Files\Contoso\contoso.exe")
        );
    }

    #[gpui_kit::test]
    fn ownership_lookup_lists_open_windows_and_matches_selection(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let window_info = owner_window_fixture();
        actions.set_owner_windows(Ok(vec![window_info.clone()]));
        actions.set_owner_window_lookup(Ok(OwnershipLookup {
            observation: OwnerObservation::from_window(&window_info),
            matches: vec![OwnerMatch {
                evidence: OwnershipEvidence::NameMatch,
                detail: "contoso".to_string(),
                install_location: None,
                ..owner_match_fixture()
            }],
            orphan_name: None,
            system_host: false,
        }));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("find-owner", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            assert!(window.try_find("owner-windows-list").is_some());
            assert!(window.try_find("owner-window-0").is_some());
        });
        cx.update(|window, cx| {
            window.click("owner-window-0", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::OwnershipResult { .. })));
        });
        cx.update(|window, _| {
            assert!(window.try_find("owner-match-0").is_some());
            assert!(window.try_find("owner-orphan").is_none());
        });
        assert!(
            actions
                .calls()
                .iter()
                .any(|call| call == "owner_window:4242")
        );
    }

    #[gpui_kit::test]
    fn ownership_lookup_offers_orphan_scan_beside_weak_name_matches(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_owner_path_lookup(Ok(OwnershipLookup {
            observation: OwnerObservation::path(r"C:\ProgramData\Contoso\cache.dat", false),
            matches: vec![OwnerMatch {
                evidence: OwnershipEvidence::NameMatch,
                detail: "Contoso".to_string(),
                install_location: None,
                ..owner_match_fixture()
            }],
            orphan_name: Some("Contoso".to_string()),
            system_host: false,
        }));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("find-owner", cx);
            window.render_frame(cx);
        });
        cx.simulate_input(r"C:\ProgramData\Contoso\cache.dat");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::OwnershipResult { .. })));
        });
        cx.update(|window, _| {
            assert!(window.try_find("owner-match-0").is_some());
            assert!(window.try_find("owner-orphan").is_some());
            assert!(window.try_find("owner-orphan-scan").is_some());
            assert!(window.try_find("owner-no-matches").is_none());
        });
    }

    #[gpui_kit::test]
    fn ownership_lookup_offers_orphan_scan_for_unknown_path(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_owner_path_lookup(Ok(OwnershipLookup {
            observation: OwnerObservation::path(r"C:\ProgramData\Contoso\cache.dat", false),
            matches: Vec::new(),
            orphan_name: Some("Contoso".to_string()),
            system_host: false,
        }));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("find-owner", cx);
            window.render_frame(cx);
        });
        cx.simulate_input(r"C:\ProgramData\Contoso\cache.dat");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            assert!(window.try_find("owner-no-matches").is_some());
            assert!(window.try_find("owner-orphan").is_some());
            assert!(window.try_find("owner-orphan-scan").is_some());
        });
        cx.update(|window, cx| {
            window.click("owner-orphan-scan", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::Leftovers { .. })));
        });
        assert!(
            actions
                .calls()
                .iter()
                .any(|call| call == "scan_target:Contoso")
        );
    }

    #[gpui_kit::test]
    fn ownership_lookup_reports_empty_path_and_backend_errors(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_owner_windows(Err("window enumeration failed".to_string()));
        actions.set_owner_path_lookup(Err("cannot inspect path".to_string()));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("find-owner", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            assert!(window.try_find("owner-windows-error").is_some());
            window.click("owner-path-submit", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::OwnershipLookup { error, busy, .. }) => {
                assert!(error.is_some());
                assert!(!busy);
            }
            _ => panic!("expected ownership lookup dialog"),
        });
        assert!(
            !actions
                .calls()
                .iter()
                .any(|call| call.starts_with("owner_path:")),
            "an empty path must not start a lookup"
        );
        cx.simulate_input(r"C:\Program Files\Contoso\missing.exe");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::OwnershipLookup { error, busy, .. }) => {
                assert_eq!(error.as_deref(), Some("cannot inspect path"));
                assert!(!busy);
            }
            _ => panic!("expected ownership lookup dialog after a backend error"),
        });
        cx.update(|window, _| {
            assert!(window.try_find("owner-lookup-error").is_some());
        });
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
        });
    }

    fn appx_app(id: &str, name: &str) -> InstalledApp {
        let mut app = app(id, name);
        app.id = format!("appx:{id}_8wekyb3d8bbwe");
        app.version = Some("2.4.1.0".to_string());
        app.publisher = Some("Contoso Labs".to_string());
        app.source = AppSource::Appx {
            family_name: format!("{id}_8wekyb3d8bbwe"),
            full_name: format!("{id}_2.4.1.0_x64__8wekyb3d8bbwe"),
        };
        app.install_scope = InstallScope::CurrentUser;
        app
    }

    #[gpui_kit::test]
    fn appx_app_offers_settings_management_instead_of_uninstall(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(vec![appx_app("Contoso.Notes", "Contoso Notes")]),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("nav-store-apps", cx);
            window.render_frame(cx);
        });
        cx.update(|window, _| {
            assert!(window.try_find("manage-appx").is_some());
            assert!(window.try_find("uninstall-app").is_none());
        });

        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| window.render_frame(cx));
        cx.simulate_keystrokes("delete");
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(
                view.modal.is_none(),
                "AppX apps must not open the uninstall confirmation"
            );
        });
        assert_eq!(
            actions
                .calls()
                .iter()
                .filter(|call| call.as_str() == "open_appx_management")
                .count(),
            1
        );

        cx.update(|window, cx| {
            window.click("manage-appx", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
        });
        assert_eq!(
            actions
                .calls()
                .iter()
                .filter(|call| call.as_str() == "open_appx_management")
                .count(),
            2
        );
    }

    #[gpui_kit::test]
    fn appx_management_failure_shows_an_outcome(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.set_open_appx_management(Err("shell unavailable".to_string()));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(vec![appx_app("Contoso.Notes", "Contoso Notes")]),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            window.click("nav-store-apps", cx);
            window.render_frame(cx);
        });
        cx.update(|window, cx| {
            window.click("manage-appx", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            let outcome = view.tasks.outcome().expect("outcome");
            assert_eq!(outcome.tone, NoticeTone::Warning);
            assert_eq!(
                outcome.title,
                view.locale.strings().appx_manage_failed_title
            );
            assert!(outcome.body.contains("Contoso Notes"), "{}", outcome.body);
            assert!(
                outcome.body.contains("shell unavailable"),
                "{}",
                outcome.body
            );
        });
    }

    #[gpui_kit::test]
    fn empty_post_uninstall_preview_does_not_park_review_strip_on_close(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.push_scan_result(Ok(leftover_session_filtered(|_| false)));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::ZhCn,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        begin_uninstall(cx);
        run_uninstall(cx);
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers { view: preview, .. }) => {
                assert!(preview.read(cx).session().preview().is_empty());
            }
            _ => panic!("expected empty leftover preview after uninstall"),
        });

        cx.update(|window, cx| {
            window.click("leftover-done", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            assert!(
                view.detached_review.is_none(),
                "closing an empty leftover preview must not park a detached review"
            );
        });
        cx.update(|window, _| {
            assert!(window.try_find("review-strip").is_none());
        });
    }

    #[gpui_kit::test]
    fn empty_post_uninstall_preview_does_not_park_review_strip_on_escape(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.push_scan_result(Ok(leftover_session_filtered(|_| false)));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::ZhCn,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        begin_uninstall(cx);
        run_uninstall(cx);
        view.update_in(cx, |view, window, cx| {
            view.modal_focus.focus(window, cx);
        });
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            assert!(
                view.detached_review.is_none(),
                "dismissing an empty leftover preview with Escape must not park a detached review"
            );
        });
        cx.update(|window, _| {
            assert!(window.try_find("review-strip").is_none());
        });
    }

    #[gpui_kit::test]
    fn hidden_empty_scan_shows_info_outcome_without_review_strip(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        actions.push_scan_result(Ok(leftover_session_filtered(|_| false)));
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        view.update(cx, |view, cx| {
            view.surface_or_store_scan_result(
                "Contoso".to_string(),
                leftover_session_filtered(|_| false),
                false,
                LeftoverRescan::Target("Contoso".to_string()),
                cx,
            );
        });
        cx.update(|window, cx| window.render_frame(cx));

        view.read_with(cx, |view, _| {
            assert!(view.modal.is_none());
            assert!(view.detached_review.is_none());
            let outcome = view.tasks.outcome().expect("empty scan outcome");
            assert_eq!(outcome.tone, NoticeTone::Info);
            assert_eq!(outcome.title, view.locale.strings().leftover_empty_title);
            assert_eq!(outcome.action, None);
        });
        cx.update(|window, cx| {
            assert!(window.try_find("task-outcome-review").is_none());
            window.click("task-outcome-dismiss", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(view.detached_review.is_none());
        });
        cx.update(|window, _| {
            assert!(window.try_find("review-strip").is_none());
        });
    }

    #[gpui_kit::test]
    fn locator_window_picker_handles_cancel_untitled_popup_reveal_and_association_scan(
        cx: &mut TestAppContext,
    ) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        // Open Locator via Ctrl+L shortcut.
        cx.simulate_keystrokes("ctrl-l");
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::OwnershipLookup { .. })));
        });
        cx.update(|window, _| {
            assert!(window.try_find("owner-pick-window").is_some());
            assert!(window.try_find("owner-drop-zone").is_some());
        });

        // 1. User cancels picking (Esc / right-click): returns calmly without error.
        actions.set_pick_window_result(Ok(None));
        cx.update(|window, cx| {
            window.click("owner-pick-window", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::OwnershipLookup { error, busy, .. }) => {
                assert!(error.is_none());
                assert!(!busy);
            }
            _ => panic!("expected Locator modal after cancelled pick"),
        });

        // 2. User picks an untitled annoying popup with PE info & parent process.
        let popup_window = OwnerWindow {
            title: String::new(),
            process_id: 9012,
            executable: Some(PathBuf::from(r"C:\Program Files\AcmePop\pop.exe")),
            class_name: Some("AdPopupFrame".to_string()),
            pe_info: Some(unis_core::PeVersionInfo {
                company_name: Some("AcmeCorp".to_string()),
                product_name: Some("AcmePop".to_string()),
                file_description: None,
            }),
            parent_process: Some(unis_core::ParentProcessInfo {
                process_id: 4001,
                executable: Some(PathBuf::from(r"C:\Program Files\AcmePop\updater.exe")),
            }),
            access_limited: false,
        };
        actions.set_pick_window_result(Ok(Some(OwnershipLookup {
            observation: OwnerObservation::from_window(&popup_window),
            matches: Vec::new(),
            orphan_name: Some("AcmePop".to_string()),
            system_host: false,
        })));
        cx.update(|window, cx| {
            window.click("owner-pick-window", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::OwnershipResult { .. })));
        });
        cx.update(|window, _| {
            assert!(window.try_find("owner-pe-info").is_some());
            assert!(window.try_find("owner-parent-process").is_some());
            assert!(window.try_find("owner-reveal-location").is_some());
            assert!(window.try_find("owner-scan-associations").is_some());
            assert!(window.try_find("owner-system-host-notice").is_none());
        });

        // 3. Reveal in Explorer (success, then error displayed inline).
        cx.update(|window, cx| {
            window.click("owner-reveal-location", cx);
        });
        cx.run_until_parked();
        assert!(
            actions
                .calls()
                .iter()
                .any(|c| c == r"reveal:C:\Program Files\AcmePop\pop.exe")
        );
        actions.set_reveal_result(Err("Explorer unavailable".to_string()));
        cx.update(|window, cx| {
            window.click("owner-reveal-location", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            assert!(window.try_find("owner-reveal-error").is_some());
        });

        // 4. Launch full association scan -> opens fresh Leftovers -> Clean goes straight to CleanupConfirm!
        cx.update(|window, cx| {
            window.click("owner-scan-associations", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(matches!(
                view.modal,
                Some(Modal::Leftovers {
                    freshness: ReviewFreshness::Fresh,
                    ..
                })
            ));
        });
        assert!(
            actions
                .calls()
                .iter()
                .any(|c| c == r"scan_associated:C:\Program Files\AcmePop\pop.exe")
        );

        open_cleanup_confirm(cx);
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::CleanupConfirm { .. })));
        });
        assert!(
            !actions.calls().iter().any(|c| c == "verify_selected"),
            "fresh association scan goes straight to CleanupConfirm without redundant rescan"
        );
    }

    #[gpui_kit::test]
    fn external_shortcut_drop_handles_valid_broken_multi_and_system_host(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::ZhCn,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        // 1. Drop valid .lnk matching an installed app.
        actions.set_owner_path_lookup(Ok(OwnershipLookup {
            observation: OwnerObservation::shortcut(
                unis_core::ShortcutInfo {
                    shortcut_path: PathBuf::from(r"C:\Users\Contoso\Desktop\Contoso.lnk"),
                    target_path: Some(PathBuf::from(r"C:\Program Files\Contoso\contoso.exe")),
                    arguments: Some("--tray".to_string()),
                    working_dir: Some(PathBuf::from(r"C:\Program Files\Contoso")),
                    target_exists: true,
                },
                Some(unis_core::PeVersionInfo {
                    company_name: Some("Contoso Labs".to_string()),
                    product_name: Some("Contoso Editor".to_string()),
                    file_description: None,
                }),
            ),
            matches: vec![owner_match_fixture()],
            orphan_name: Some("Contoso Editor".to_string()),
            system_host: false,
        }));
        view.update_in(cx, |view, window, cx| {
            view.handle_external_drop(
                &[PathBuf::from(r"C:\Users\Contoso\Desktop\Contoso.lnk")],
                window,
                cx,
            );
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            assert!(window.try_find("owner-match-0").is_some());
            assert!(window.try_find("owner-match-scan-0").is_some());
            assert!(window.try_find("owner-match-uninstall-0").is_some());
            assert!(window.try_find("owner-shortcut-missing").is_none());
            assert!(window.try_find("owner-drop-notice").is_none());
        });

        // 2. Drop multiple paths with a broken shortcut -> shows multi-drop notice & broken badge.
        actions.set_owner_path_lookup(Ok(OwnershipLookup {
            observation: OwnerObservation::shortcut(
                unis_core::ShortcutInfo {
                    shortcut_path: PathBuf::from(r"C:\Users\Contoso\Desktop\Ghost.lnk"),
                    target_path: Some(PathBuf::from(r"C:\Program Files\Ghost\ghost.exe")),
                    arguments: None,
                    working_dir: None,
                    target_exists: false,
                },
                None,
            ),
            matches: Vec::new(),
            orphan_name: Some("Ghost".to_string()),
            system_host: false,
        }));
        view.update_in(cx, |view, window, cx| {
            view.handle_external_drop(
                &[
                    PathBuf::from(r"C:\Users\Contoso\Desktop\Ghost.lnk"),
                    PathBuf::from(r"C:\Users\Contoso\Desktop\Second.lnk"),
                ],
                window,
                cx,
            );
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            assert!(window.try_find("owner-drop-notice").is_some());
            assert!(window.try_find("owner-shortcut-missing").is_some());
            assert!(window.try_find("owner-scan-associations").is_some());
        });

        // 3. Drop a Windows system host -> shows warning and hides all scan actions.
        actions.set_owner_path_lookup(Ok(OwnershipLookup {
            observation: OwnerObservation::path(r"C:\Windows\System32\rundll32.exe", false),
            matches: Vec::new(),
            orphan_name: None,
            system_host: true,
        }));
        view.update_in(cx, |view, window, cx| {
            view.handle_external_drop(
                &[PathBuf::from(r"C:\Windows\System32\rundll32.exe")],
                window,
                cx,
            );
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            assert!(window.try_find("owner-system-host-notice").is_some());
            assert!(window.try_find("owner-scan-associations").is_none());
            assert!(window.try_find("owner-orphan").is_none());
            assert!(window.try_find("owner-reveal-location").is_some());
        });
    }

    #[gpui_kit::test]
    fn locator_window_list_filters_untitled_popups_and_fits_scales_themes_and_locales(
        cx: &mut TestAppContext,
    ) {
        let actions = Arc::new(FakeActions::new());
        let titled = owner_window_fixture();
        let untitled_popup = OwnerWindow {
            title: String::new(),
            process_id: 7777,
            executable: Some(PathBuf::from(r"C:\Program Files\PromoTool\promo.exe")),
            class_name: Some("PromoPopupClass".to_string()),
            pe_info: None,
            parent_process: None,
            access_limited: false,
        };
        actions.set_owner_windows(Ok(vec![titled, untitled_popup.clone()]));
        actions.set_owner_window_lookup(Ok(OwnershipLookup {
            observation: OwnerObservation::from_window(&untitled_popup),
            matches: Vec::new(),
            orphan_name: Some("PromoTool".to_string()),
            system_host: false,
        }));

        for locale in [Locale::ZhCn, Locale::En] {
            let (view, cx) =
                open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions.clone(), locale);
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));

            cx.update(|window, cx| {
                window.click("find-owner", cx);
                window.render_frame(cx);
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));

            for (theme_pref, scale) in [
                (ThemePreference::Light, 1.0_f32),
                (ThemePreference::Dark, 1.25_f32),
                (ThemePreference::Light, 1.5_f32),
                (ThemePreference::Dark, 2.0_f32),
            ] {
                view.update_in(cx, |view, window, cx| {
                    view.set_theme_preference(theme_pref, window, cx);
                    view.capture_viewport = Some(size(px(900.), px(560.)));
                });
                cx.update(|window, cx| {
                    window.set_rem_size(px(16. * scale));
                    window.render_frame(cx);
                    assert!(window.try_find("owner-pick-window").is_some());
                    assert!(window.try_find("owner-dialog-cancel").is_some());
                });
            }

            // Filter window list to only the untitled popup and open its inspection result.
            view.update_in(cx, |view, window, cx| {
                if let Some(Modal::OwnershipLookup { window_filter, .. }) = &view.modal {
                    window_filter.update(cx, |input, cx| {
                        input.set_value("PromoPopup", window, cx);
                    });
                }
            });
            cx.update(|window, cx| {
                window.set_rem_size(px(16.));
                window.render_frame(cx);
                assert!(window.try_find("owner-window-0").is_some());
                assert!(window.try_find("owner-window-1").is_none());
                window.click("owner-window-0", cx);
                window.render_frame(cx);
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.render_frame(cx);
                assert!(window.try_find("owner-pick-again").is_some());
                assert!(window.try_find("owner-result-close").is_some());
                assert!(window.try_find("owner-scan-associations").is_some());
            });
        }
    }

    #[gpui_kit::test]
    fn dropping_file_while_review_is_open_parks_review_instead_of_discarding_it(
        cx: &mut TestAppContext,
    ) {
        let actions = Arc::new(FakeActions::new());
        let (view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        open_scan_from_toolbar(cx);
        submit_manual_scan(cx, "Contoso");
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::Leftovers { .. })));
            assert!(view.detached_review.is_none());
        });

        actions.set_owner_path_lookup(Ok(OwnershipLookup {
            observation: OwnerObservation::path(r"C:\Program Files\Fabrikam\app.exe", false),
            matches: Vec::new(),
            orphan_name: Some("Fabrikam".to_string()),
            system_host: false,
        }));
        view.update_in(cx, |view, window, cx| {
            view.handle_external_drop(
                &[PathBuf::from(r"C:\Program Files\Fabrikam\app.exe")],
                window,
                cx,
            );
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::OwnershipResult { .. })));
            assert!(
                view.detached_review.is_some(),
                "dropping a shortcut while reviewing leftovers must park the active review"
            );
        });
    }

    #[gpui_kit::test]
    fn backing_out_of_cached_cleanup_confirm_re_verifies_newly_checked_cached_items(
        cx: &mut TestAppContext,
    ) {
        let actions = Arc::new(FakeActions::new());
        actions.set_scan_result(Ok(global_leftover_session()));
        let (_view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        // Initial global scan -> check item 0 -> close -> reopen from cache.
        open_scan_from_toolbar(cx);
        cx.update(|window, cx| window.click("scan-global", cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("leftover-item-0", cx);
            window.render_frame(cx);
        });
        close_leftover_preview(cx);

        open_scan_from_toolbar(cx);
        cx.update(|window, cx| window.click("scan-global", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        // First Clean click verifies selected item 0 (item 1 remains unselected & unverified).
        open_cleanup_confirm(cx);
        assert_eq!(
            actions
                .calls()
                .iter()
                .filter(|c| c.as_str() == "verify_selected")
                .count(),
            1
        );

        // User backs out, checks previously unverified item 1, and clicks Clean again.
        cx.update(|window, cx| {
            window.click("leftover-cleanup-back", cx);
            window.render_frame(cx);
            window.click("leftover-item-1", cx);
            window.render_frame(cx);
        });
        open_cleanup_confirm(cx);
        assert_eq!(
            actions
                .calls()
                .iter()
                .filter(|c| c.as_str() == "verify_selected")
                .count(),
            2,
            "selecting another unverified item from a cached review must trigger fast verification"
        );
    }

    #[gpui_kit::test]
    fn settings_category_rail_search_and_new_preferences_work(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend.clone(),
        );
        cx.run_until_parked();
        tall_settings_window(cx);
        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
        });

        // Toggle details pane off in General and confirm details pane disappears on Software tab.
        cx.update(|window, cx| {
            window.click("settings-details-visible", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            backend.last_saved().map(|s| s.details_pane_visible),
            Some(false)
        );
        cx.update(|window, cx| {
            window.click("nav-software", cx);
            window.render_frame(cx);
            assert!(
                window.try_find("details-pane").is_none(),
                "hiding details pane removes it from the workspace"
            );
            window.click("nav-settings", cx);
            window.render_frame(cx);
        });

        // Navigate across Uninstall, Safety, and Updates categories and toggle settings.
        cx.update(|window, cx| {
            window.click("settings-cat-uninstall", cx);
            window.render_frame(cx);
            window.click("settings-auto-scan", cx);
            window.click("settings-default-backup", cx);
            window.click("settings-timeout-60", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        let saved = backend.last_saved().expect("settings saved");
        assert!(!saved.auto_scan_after_uninstall);
        assert!(!saved.default_backup_before_cleanup);
        assert_eq!(saved.uninstall_timeout_secs, 3600);

        cx.update(|window, cx| {
            window.click("settings-cat-safety", cx);
            window.render_frame(cx);
            window.click("settings-hr-system-components", cx);
            window.click("settings-hr-appx-removal", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        let saved = backend.last_saved().expect("safety saved");
        assert!(saved.high_risk.allow_system_components);
        assert!(saved.high_risk.allow_appx_removal);

        cx.update(|window, cx| {
            window.click("settings-cat-updates", cx);
            window.render_frame(cx);
            window.click("settings-channel-rc", cx);
            window.click("settings-force-warp", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        let saved = backend.last_saved().expect("updates saved");
        assert_eq!(saved.updates.channel, unis_core::UpdateChannel::Rc);
        assert!(saved.diagnostics.force_software_rendering);

        // Live search filters across categories and reports empty state when unmatched.
        cx.update(|window, cx| {
            let input = view.read(cx).settings_search.clone();
            input.update(cx, |state, cx| state.set_value("WARP", window, cx));
            window.render_frame(cx);
            assert!(window.try_find("settings-force-warp").is_some());
            assert!(window.try_find("settings-language-en").is_none());

            input.update(cx, |state, cx| {
                state.set_value("zzzz-no-such-setting", window, cx)
            });
            window.render_frame(cx);
            assert!(window.try_find("settings-no-matches").is_some());
        });
    }

    #[gpui_kit::test]
    fn about_page_disclosures_and_self_uninstall_flow(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (_view, cx) = open_view_with_actions(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
        );
        cx.run_until_parked();
        tall_settings_window(cx);
        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
            window.click("settings-cat-about", cx);
            window.render_frame(cx);
            assert!(window.try_find("settings-about-hero").is_some());
            assert!(window.try_find("settings-about-changelog-body").is_none());
            assert!(window.try_find("settings-about-licenses-body").is_none());

            window.click("settings-about-whats-new", cx);
            window.render_frame(cx);
            assert!(window.try_find("settings-about-changelog-body").is_some());

            window.click("settings-about-licenses", cx);
            window.render_frame(cx);
            assert!(window.try_find("settings-about-licenses-body").is_some());

            window.click("settings-self-uninstall", cx);
            window.render_frame(cx);
            assert!(window.try_find("self-uninstall-confirm").is_some());
            window.click("self-uninstall-confirm", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert!(actions.calls().contains(&"self_uninstall".to_string()));
    }

    #[gpui_kit::test]
    fn daily_ux_quick_filters_export_context_menu_columns_and_integration(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let backend = Arc::new(MemorySettingsBackend::default());
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            actions.clone(),
            Locale::En,
            backend.clone(),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        // Quick filters narrow rows cleanly and reset via filter-chip-all.
        cx.update(|window, cx| {
            window.click("filter-chip-user", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            assert_eq!(view.table.read(cx).delegate().rows_count(cx), 1);
        });
        cx.update(|window, cx| {
            window.click("filter-chip-all", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
        });

        // Export CSV and JSON invoke AppActions::export_inventory.
        cx.update(|window, cx| {
            window.click("export-csv", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert!(actions.calls().iter().any(|c| c == "export:csv:2"));

        cx.update(|window, cx| {
            window.click("export-json", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert!(actions.calls().iter().any(|c| c == "export:json:2"));

        // Details quick actions open folder & registry editor (select Contoso which has an install folder).
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.table
                    .update(cx, |table, cx| table.set_selected_row(0, cx));
            });
            window.render_frame(cx);
            window.click("details-open-folder", cx);
            window.click("details-open-regedit", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert!(actions.calls().iter().any(|c| c.starts_with("reveal:")));
        assert!(
            actions
                .calls()
                .iter()
                .any(|c| c.starts_with("open_regedit:"))
        );

        // Context menu opens and can add an app to exclusions.
        cx.update(|window, cx| {
            let app = fixture_apps().remove(0);
            view.update(cx, |view, cx| {
                view.open_app_context_menu(app, point(px(120.), px(180.)), cx);
            });
            window.render_frame(cx);
            assert!(window.try_find("app-context-menu").is_some());
            window.click("ctx-exclude-app", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            backend.last_saved().map(|s| s.exclusions.app_ids.len()),
            Some(1)
        );

        // Shortcuts modal opens from quick-filter bar and closes on close button.
        cx.update(|window, cx| {
            window.click("open-shortcuts", cx);
            window.render_frame(cx);
            assert!(window.try_find("shortcuts-modal").is_some());
            window.click("shortcuts-close", cx);
            window.render_frame(cx);
            assert!(window.try_find("shortcuts-modal").is_none());
        });

        // Visible columns toggle updates live table column count.
        tall_settings_window(cx);
        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
            window.click("settings-col-publisher", cx);
            window.click("settings-col-install-date", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, cx| {
            assert_eq!(view.table.read(cx).delegate().columns_count(cx), 3);
        });

        // Windows integration toggles invoke AppActions hooks.
        cx.update(|window, cx| {
            window.click("settings-cat-safety", cx);
            window.render_frame(cx);
            window.click("settings-cli-path", cx);
            window.click("settings-explorer-menu", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert!(actions.calls().contains(&"cli_path:true".to_string()));
        assert!(actions.calls().contains(&"explorer_menu:true".to_string()));
    }

    #[gpui_kit::test]
    fn backups_modal_shows_retention_notice_for_old_backups(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let (_view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.click("open-backups", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            // Fixture backups use created_at_unix = 1700000000 (2023), older than default 30d retention.
            assert!(
                window.try_find("backups-retention-notice").is_some(),
                "old backups trigger the quarantine review notice"
            );
        });
    }

    #[gpui_kit::test]
    fn m8_batch_uninstall_appx_opt_in_and_reappearance_flows_work(cx: &mut TestAppContext) {
        let actions = Arc::new(FakeActions::new());
        let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
            high_risk: unis_core::HighRiskSettings {
                allow_appx_removal: true,
                ..unis_core::HighRiskSettings::default()
            },
            ..UiSettings::default()
        }));
        let mut apps = fixture_apps();
        apps.push(InstalledApp {
            id: "appx:Contoso.Store_abc".to_string(),
            name: "Contoso Store".to_string(),
            version: Some("1.0.0.0".to_string()),
            publisher: Some("Contoso".to_string()),
            install_location: None,
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Appx {
                family_name: "Contoso.Store_abc".to_string(),
                full_name: "Contoso.Store_1.0.0.0_x64__abc".to_string(),
            },
            install_scope: InstallScope::CurrentUser,
            system_component: false,
            is_update: false,
        });
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::sequence([Ok(apps.clone()), Ok(apps.clone()), Ok(apps.clone())]),
            actions.clone(),
            Locale::En,
            backend.clone(),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        // 1. Enqueue two desktop apps into batch queue and run sequential batch uninstall.
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.enqueue_batch_uninstall(apps[0].clone(), cx);
                view.enqueue_batch_uninstall(apps[1].clone(), cx);
            });
            window.render_frame(cx);
            assert!(window.try_find("batch-queue-bar").is_some());
            window.click("batch-start", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(view.batch_queue.is_empty());
            let outcome = view.tasks.outcome().expect("batch outcome");
            assert_eq!(outcome.title, "Batch uninstall complete");
        });

        // 2. Store app shows in-app Remove package button when allow_appx_removal is on.
        cx.update(|window, cx| {
            window.click("nav-store-apps", cx);
            window.render_frame(cx);
            assert!(window.try_find("details-remove-appx").is_some());
            window.click("details-remove-appx", cx);
            window.render_frame(cx);
            assert!(window.try_find("appx-remove-confirm-modal").is_some());
            window.click("appx-remove-confirm", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert!(
            actions
                .calls()
                .contains(&"remove_appx:Contoso.Store_1.0.0.0_x64__abc".to_string())
        );

        // 3. Reappearance banner surfaces previously removed app and persists dismissal.
        cx.update(|window, cx| {
            window.click("nav-software", cx);
            window.render_frame(cx);
            view.update(cx, |view, cx| {
                view.history.history.push(
                    1_700_000_000,
                    HistoryKind::Uninstall {
                        app_id: apps[0].id.clone(),
                        app_name: apps[0].name.clone(),
                        receipt: Some(UninstallReceipt {
                            app_id: apps[0].id.clone(),
                            app_name: apps[0].name.clone(),
                            install_location: None,
                            outcome: ExitOutcome::Success,
                            exit_code: Some(0),
                            elevated: false,
                            process_left_running: false,
                            verification: UninstallVerification {
                                state: RemovalState::ConfirmedRemoved,
                                registration_present: Some(false),
                                installation_present: Some(false),
                            },
                            cleanup: unis_core::CleanupReceipt::default(),
                            irreversible_changes: Vec::new(),
                        }),
                        error: None,
                        rechecked_at: None,
                    },
                );
                view.recompute_intelligence_caches();
                cx.notify();
            });
            window.render_frame(cx);
            assert!(window.try_find("reappearance-banner").is_some());
            window.click("reappearance-dismiss-0", cx);
            window.render_frame(cx);
            assert!(window.try_find("reappearance-banner").is_none());
        });
        cx.run_until_parked();
        assert_eq!(
            backend
                .last_saved()
                .map(|s| s.intelligence.dismissed_reappearances.len()),
            Some(1)
        );
    }

    #[gpui_kit::test]
    fn m9_diagnostic_report_composer_generates_scrubbed_preview_and_copies(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            Arc::new(MemorySettingsBackend::default()),
        );
        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
            window.click("settings-cat-updates", cx);
            window.render_frame(cx);
            assert!(window.try_find("settings-diag-generate").is_some());
            assert!(window.try_find("settings-diag-preview").is_none());
            window.click("settings-diag-generate", cx);
            window.render_frame(cx);
            assert!(window.try_find("settings-diag-preview").is_some());
            assert!(window.try_find("settings-diag-copy").is_some());
            assert!(window.try_find("settings-diag-save").is_some());
            window.click("settings-diag-copy", cx);
            window.render_frame(cx);
        });
        let preview = view.read_with(cx, |view, _| view.diagnostic_preview.clone());
        let report = preview.expect("diagnostic report generated");
        assert!(report.markdown.contains("unis Diagnostic Report"));
        assert!(report.github_issue_url.starts_with("https://github.com/"));
    }

    #[gpui_kit::test]
    fn m10_update_check_and_traditional_chinese_locale_switching_work(cx: &mut TestAppContext) {
        let backend = Arc::new(MemorySettingsBackend::default());
        let (view, cx) = open_view_with_settings(
            cx,
            FakeSource::ok(fixture_apps()),
            Arc::new(FakeActions::new()),
            Locale::En,
            backend.clone(),
        );
        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
            window.click("settings-language-zh-tw", cx);
            window.render_frame(cx);
            window.click("settings-cat-updates", cx);
            window.render_frame(cx);
            assert!(window.try_find("settings-check-updates").is_some());
            window.click("settings-check-updates", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("settings-update-result").is_some());
        });
        assert_eq!(view.read_with(cx, |v, _| v.locale), Locale::ZhTw);
        assert_eq!(
            backend.last_saved().and_then(|s| s.language),
            Some(AppLanguage::ZhTw)
        );
    }
}
