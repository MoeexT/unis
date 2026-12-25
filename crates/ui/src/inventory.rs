//! Installed-application list, search, sorting, and details view.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, FocusTrapElement as _, Icon, SelectionKey, Sizable as _,
    TITLE_BAR_HEIGHT, Theme, ThemeMode, TitleBar,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    clipboard::Clipboard,
    h_flex,
    input::{Input, InputEvent, InputState},
    radio::Radio,
    scroll::ScrollableElement as _,
    status_bar::StatusBar,
    table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use unis_app::{
    AppIcon, CleanupCancellation, CleanupMode, CleanupOutcome, CleanupPhase, CleanupProgress,
    LeftoverPreviewSession, LeftoverScanPhase, LeftoverScanProgress, LeftoverSnapshotSession,
    RestorePlan, RestoreReport, describe_uninstall_command,
};
use unis_core::{
    AppFilter, AppLanguage, AppSortKey, AppSource, BackupSummary, ColumnWidths, ExitOutcome,
    INSTALL_DATE_COLUMN_MAX_WIDTH, INSTALL_DATE_COLUMN_MIN_WIDTH, InstallScope, InstalledApp,
    JobState, NAME_COLUMN_MAX_WIDTH, NAME_COLUMN_MIN_WIDTH, PUBLISHER_COLUMN_MAX_WIDTH,
    PUBLISHER_COLUMN_MIN_WIDTH, SIZE_COLUMN_MAX_WIDTH, SIZE_COLUMN_MIN_WIDTH, SortDirection,
    SortSpec, ThemePreference, UiSettings, UninstallMode, UninstallPlan, UninstallResult,
    VERSION_COLUMN_MAX_WIDTH, VERSION_COLUMN_MIN_WIDTH, query_app_indices,
};

use crate::actions::{AppActions, ScanActionError, SystemActions, UninstallProgress};
use crate::components::{
    ActionTone, action_button, app_icon, disclosure_toggle, fact_line, flag_badge, notice_panel,
    notice_presentation, pane_heading, pill, progress_meter, state_icon, state_view,
};
use crate::format::{format_install_date, format_size_bytes, format_size_kb};
use crate::i18n::{Locale, Strings};
use crate::leftover::{LeftoverPreviewView, target_label};
use crate::task::{
    CancelEffect, NoticeTone, ScanRetry, TaskBoard, TaskOutcome, TaskOutcomeAction, TaskStage,
};
use crate::theme::{self, metrics};

actions!(unis_inventory, [FocusSearch, CloseModal, UninstallSelected]);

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

/// Main window content: toolbar, virtualized list, details, and status bar.
pub struct InventoryView {
    locale: Locale,
    default_locale: Locale,
    settings: UiSettings,
    settings_backend: Arc<dyn SettingsBackend>,
    settings_revision: u64,
    settings_error: Option<SettingsError>,
    source: Arc<dyn InventorySource>,
    icon_source: Arc<dyn IconSource>,
    actions: Arc<dyn AppActions>,
    search: Entity<InputState>,
    table: Entity<TableState<AppTable>>,
    column_resize: Option<LiveColumnResize>,
    snapshot: Option<Arc<[InstalledApp]>>,
    icons: Arc<BTreeMap<String, Arc<RenderImage>>>,
    filter: AppFilter,
    selected_id: Option<String>,
    loading: bool,
    error: Option<String>,
    generation: u64,
    icon_generation: u64,
    backups: BackupListState,
    backup_generation: u64,
    leftover_cache: LeftoverScanCache,
    tasks: TaskBoard,
    detached_review: Option<DetachedReview>,
    modal: Option<Modal>,
    modal_focus: FocusHandle,
    task_focus: FocusHandle,
    _load_task: Option<Task<()>>,
    _icon_task: Option<Task<()>>,
    _flow_task: Option<Task<()>>,
    _backup_task: Option<Task<()>>,
    _settings_load_task: Option<Task<()>>,
    _settings_save_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsErrorKind {
    Load,
    Save,
    Reset,
}

#[derive(Debug, Clone)]
struct SettingsError {
    kind: SettingsErrorKind,
    detail: String,
}

enum SettingsWrite {
    Save(UiSettings),
    Reset,
}

#[derive(Clone)]
enum CleanupState {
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

#[derive(Default)]
struct BackupListState {
    loading: bool,
    items: Option<Vec<BackupSummary>>,
    error: Option<String>,
}

#[derive(Clone)]
enum LeftoverRescan {
    AfterUninstall {
        app: Arc<InstalledApp>,
        baseline: Option<Arc<LeftoverSnapshotSession>>,
    },
    Target(String),
    Global,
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
    cleanup: CleanupState,
}

impl LeftoverRescan {
    fn same_target(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Global, Self::Global) => true,
            (Self::Target(left), Self::Target(right)) => {
                leftover_target_key(left) == leftover_target_key(right)
            }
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
        LeftoverRescan::Global => actions.scan_global_leftovers(cancel, progress),
    }
}

enum Modal {
    Settings,
    ScanInput {
        input: Entity<InputState>,
        error: Option<String>,
        notice: Option<String>,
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
        cleanup: CleanupState,
    },
    CleanupConfirm {
        view: Entity<LeftoverPreviewView>,
        app_name: String,
        reboot_required: bool,
        rescan: LeftoverRescan,
        mode: CleanupMode,
    },
    Backups {
        error: Option<String>,
    },
    RestoreConfirm {
        plan: RestorePlan,
        overwrite: bool,
    },
    DeleteBackupConfirm {
        backup: BackupSummary,
    },
}

enum UninstallFlowEvent {
    Progress(UninstallProgress),
    Finished {
        baseline: Box<Option<LeftoverSnapshotSession>>,
        result: Result<UninstallResult, String>,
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
            Arc::new(SystemSettingsBackend),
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
            Arc::new(NoopSettingsBackend),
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
            settings_backend,
        )
    }

    fn build(
        window: &mut Window,
        cx: &mut Context<Self>,
        source: Arc<dyn InventorySource>,
        icon_source: Arc<dyn IconSource>,
        actions: Arc<dyn AppActions>,
        locale: Locale,
        settings_backend: Arc<dyn SettingsBackend>,
    ) -> Self {
        let default_locale = locale;
        let settings = UiSettings::default();
        let strings = locale.strings();
        let search = cx
            .new(|cx| InputState::new(window, cx).placeholder(strings.search_placeholder.clone()));
        let table = cx.new(|cx| {
            let mut delegate = AppTable::new(locale);
            delegate.set_column_widths(settings.column_widths);
            TableState::new(delegate, window, cx)
                .sortable(true)
                .col_movable(false)
                .col_resizable(true)
        });
        let modal_focus = cx.focus_handle();
        let task_focus = cx.focus_handle();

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
                    cx.notify();
                }
                TableEvent::ClearSelection => {
                    this.selected_id = None;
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
                this.reconcile_live_column_resize(&table, cx);
            },
        );
        let appearance_subscription = cx.observe_window_appearance(window, |this, window, cx| {
            if this.settings.theme == ThemePreference::System {
                apply_theme_preference(ThemePreference::System, Some(window), cx);
                cx.notify();
            }
        });
        let bounds_subscription = cx.observe_window_bounds(window, |this, window, cx| {
            this.update_column_fit(window, cx);
        });

        let mut view = Self {
            locale,
            default_locale,
            settings,
            settings_backend,
            settings_revision: 0,
            settings_error: None,
            source,
            icon_source,
            actions,
            search,
            table,
            column_resize: None,
            snapshot: None,
            icons: Arc::new(BTreeMap::new()),
            filter: AppFilter::new(),
            selected_id: None,
            loading: false,
            error: None,
            generation: 0,
            icon_generation: 0,
            backups: BackupListState::default(),
            backup_generation: 0,
            leftover_cache: LeftoverScanCache::default(),
            tasks: TaskBoard::default(),
            detached_review: None,
            modal: None,
            modal_focus,
            task_focus,
            _load_task: None,
            _icon_task: None,
            _flow_task: None,
            _backup_task: None,
            _settings_load_task: None,
            _settings_save_task: None,
            _subscriptions: vec![
                search_subscription,
                table_subscription,
                table_resize_observation,
                appearance_subscription,
                bounds_subscription,
            ],
        };
        view.update_column_fit(window, cx);
        view.load_settings(window, cx);
        view.reload(cx);
        view.refresh_backups(cx);
        view.search.update(cx, |input, cx| {
            input.focus(window, cx);
        });
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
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

    fn apply_snapshot(&mut self, snapshot: Arc<[InstalledApp]>, cx: &mut Context<Self>) {
        let previous_id = self.selected_id.clone();
        let filter = self.filter.clone();
        self.snapshot = Some(snapshot.clone());
        self.table.update(cx, |table, cx| {
            table
                .delegate_mut()
                .replace_snapshot(snapshot.clone(), filter);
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

    fn rebuild_rows(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter.clone();
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_filter(filter);
            table.refresh(cx);
        });
        self.normalize_selection(cx);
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
                if view.settings_revision != revision {
                    return;
                }
                match result {
                    Ok(settings) => {
                        view.settings_error = None;
                        view.apply_settings(settings, window, cx);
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
        let filter_changed =
            self.settings.include_system_and_updates != settings.include_system_and_updates;
        let widths_changed = self.settings.column_widths != settings.column_widths;
        self.settings = settings;
        self.update_locale(locale, window, cx);
        apply_theme_preference(self.settings.theme, Some(window), cx);
        self.filter.include_system_and_updates = self.settings.include_system_and_updates;
        if filter_changed {
            self.rebuild_rows(cx);
        }
        if widths_changed {
            let widths = self.settings.column_widths;
            self.table.update(cx, |table, cx| {
                table.delegate_mut().set_column_widths(widths);
                table.refresh(cx);
            });
        }
        cx.notify();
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

    fn set_language_preference(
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
        self.settings.theme = theme;
        apply_theme_preference(theme, Some(window), cx);
        self.note_settings_changed(cx);
    }

    fn set_include_system_and_updates(&mut self, checked: bool, cx: &mut Context<Self>) {
        if self.filter.include_system_and_updates == checked
            && self.settings.include_system_and_updates == checked
        {
            return;
        }
        self.filter.include_system_and_updates = checked;
        self.settings.include_system_and_updates = checked;
        self.rebuild_rows(cx);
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

    fn reset_column_widths(&mut self, cx: &mut Context<Self>) {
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

    fn update_column_fit(&mut self, window: &Window, cx: &mut Context<Self>) {
        let viewport = f32::from(window.viewport_size().width);
        let available = viewport - f32::from(metrics::DETAILS_WIDTH);
        let available = (available > 0.).then(|| px(available));
        self.table.update(cx, |table, cx| {
            if table.delegate_mut().set_available_width(available) {
                table.refresh(cx);
            }
        });
    }

    fn reset_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_settings(UiSettings::default(), window, cx);
        self.settings_revision = self.settings_revision.wrapping_add(1);
        self.enqueue_settings_write(SettingsWrite::Reset, cx);
        cx.notify();
    }

    fn note_settings_changed(&mut self, cx: &mut Context<Self>) {
        self.settings_revision = self.settings_revision.wrapping_add(1);
        let snapshot = self.settings.clone();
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
        let include_changed =
            self.filter.include_system_and_updates || self.settings.include_system_and_updates;
        self.filter.include_system_and_updates = false;
        if include_changed {
            self.settings.include_system_and_updates = false;
        }
        self.search.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.rebuild_rows(cx);
        if include_changed {
            self.note_settings_changed(cx);
        }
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

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some() {
            return;
        }
        self.modal = Some(Modal::Settings);
        self.modal_focus.focus(window, cx);
        cx.notify();
    }

    fn cached_leftover_session(&self, rescan: &LeftoverRescan) -> Option<LeftoverPreviewSession> {
        match rescan {
            LeftoverRescan::Global => self.leftover_cache.global.clone(),
            LeftoverRescan::Target(target) => self
                .leftover_cache
                .targets
                .get(&leftover_target_key(target))
                .cloned(),
            LeftoverRescan::AfterUninstall { .. } => None,
        }
    }

    fn store_leftover_session(
        &mut self,
        rescan: &LeftoverRescan,
        session: &LeftoverPreviewSession,
    ) {
        match rescan {
            LeftoverRescan::Global => {
                self.leftover_cache.global = Some(session.clone());
            }
            LeftoverRescan::Target(target) => {
                let key = leftover_target_key(target);
                if self.leftover_cache.targets.len() >= MAX_CACHED_TARGET_SCANS
                    && !self.leftover_cache.targets.contains_key(&key)
                    && let Some(oldest) = self.leftover_cache.targets.keys().next().cloned()
                {
                    self.leftover_cache.targets.remove(&oldest);
                }
                self.leftover_cache.targets.insert(key, session.clone());
            }
            LeftoverRescan::AfterUninstall { .. } => {}
        }
    }

    fn clear_leftover_cache(&mut self) {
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
        let rescan = LeftoverRescan::Target(target.clone());
        if let Some(session) = self.cached_leftover_session(&rescan) {
            self.show_leftover_preview(target, session, false, rescan, cx);
            self.modal_focus.focus(window, cx);
            cx.notify();
            return;
        }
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
            self.show_leftover_preview(scope, session, false, LeftoverRescan::Global, cx);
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
                self.leftover_cache.global = Some(session.clone());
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
        cx: &mut Context<Self>,
    ) {
        self.tasks.dismiss_outcome();
        let view = self.review_entity(session, &rescan, cx);
        self.modal = Some(Modal::Leftovers {
            view,
            app_name,
            reboot_required,
            rescan,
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
        cleanup: CleanupState,
    ) {
        self.detached_review = Some(DetachedReview {
            view,
            app_name,
            reboot_required,
            rescan,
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

    fn surface_or_store_scan_result(
        &mut self,
        app_name: String,
        session: LeftoverPreviewSession,
        reboot_required: bool,
        rescan: LeftoverRescan,
        cx: &mut Context<Self>,
    ) {
        if self.can_surface_review() {
            self.show_leftover_preview(app_name, session, reboot_required, rescan, cx);
            return;
        }
        let strings = self.locale.strings();
        let count = session.preview().counts().total().to_string();
        let view = self.review_entity(session, &rescan, cx);
        self.detach_review(view, app_name, reboot_required, rescan, CleanupState::Idle);
        self.tasks.show_outcome(
            TaskOutcome::new(
                NoticeTone::Success,
                strings.scan_complete_title.clone(),
                Strings::fill(&strings.scan_complete_body, &[("count", &count)]),
            )
            .with_review(),
        );
    }

    fn open_uninstall_dialog(
        &mut self,
        app: InstalledApp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tasks.active().is_some() {
            return;
        }
        let mode = if supports_silent_uninstall(&app) {
            UninstallMode::Silent
        } else {
            UninstallMode::Interactive
        };
        let plan = self.actions.plan_uninstall(&app, mode);
        self.modal = Some(Modal::UninstallConfirm {
            app: Box::new(app),
            mode,
            plan,
        });
        self.modal_focus.focus(window, cx);
        cx.notify();
    }

    fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Modal::Leftovers {
            view,
            app_name,
            reboot_required,
            rescan,
            cleanup,
        }) = self.modal.take()
        {
            self.detach_review(view, app_name, reboot_required, rescan, cleanup);
        }
        self.search.update(cx, |input, cx| {
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn dismiss_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                cleanup,
            } => {
                self.detach_review(view, app_name, reboot_required, rescan, cleanup);
                None
            }
            Modal::CleanupConfirm {
                view,
                app_name,
                reboot_required,
                rescan,
                ..
            } => Some(Modal::Leftovers {
                view,
                app_name,
                reboot_required,
                rescan,
                cleanup: CleanupState::Idle,
            }),
            Modal::RestoreConfirm { .. } | Modal::DeleteBackupConfirm { .. } => {
                Some(Modal::Backups { error: None })
            }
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
            self.open_uninstall_dialog(app, window, cx);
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
                actions.execute_uninstall(&plan, &cancel, &mut |event| {
                    let _ = sender.send_blocking(UninstallFlowEvent::Progress(event));
                })
            };
            let _ = sender.send_blocking(UninstallFlowEvent::Finished {
                baseline: Box::new(baseline),
                result,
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
                    UninstallFlowEvent::Finished { baseline, result } => {
                        let _ = this.update(cx, |view, cx| {
                            if view.tasks.finish(id) {
                                view.finish_uninstall(*app, *baseline, result, cx);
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
        cx: &mut Context<Self>,
    ) {
        self.clear_leftover_cache();
        self.reload(cx);
        match result {
            Ok(outcome)
                if matches!(
                    outcome.outcome,
                    ExitOutcome::Success | ExitOutcome::SuccessRebootRequired
                ) =>
            {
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
                self.tasks.show_outcome(TaskOutcome::new(tone, title, body));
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
            CleanupState::Idle,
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
                    cx,
                );
            },
        );
        self.task_focus.focus(window, cx);
    }

    fn finish_leftover_rescan(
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
                previous.update(cx, |view, cx| view.replace_session(fresh, cx));
                if surface {
                    self.modal = Some(Modal::Leftovers {
                        view: previous,
                        app_name,
                        reboot_required,
                        rescan,
                        cleanup: CleanupState::Idle,
                    });
                } else {
                    self.detach_review(
                        previous,
                        app_name,
                        reboot_required,
                        rescan,
                        CleanupState::Idle,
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
                        cleanup,
                    });
                } else {
                    self.detach_review(previous, app_name, reboot_required, rescan, cleanup);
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
                        cleanup,
                    });
                } else {
                    self.detach_review(previous, app_name, reboot_required, rescan, cleanup);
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
                cleanup: CleanupState::Idle,
            });
            return;
        }
        let view = view.clone();
        self.detach_review(
            view.clone(),
            app_name.clone(),
            reboot_required,
            rescan.clone(),
            CleanupState::Idle,
        );
        let strings = self.locale.strings();
        let title = strings.leftover_rescan_title.clone();
        let actions = self.actions.clone();
        let scan_rescan = rescan.clone();
        self.spawn_scan_flow(
            title,
            false,
            cx,
            move |cancel, progress| scan_for_rescan(actions, &scan_rescan, cancel, progress),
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
                            cleanup: CleanupState::Idle,
                        });
                    } else {
                        self.modal = Some(Modal::CleanupConfirm {
                            view: previous,
                            app_name,
                            reboot_required,
                            rescan,
                            mode: CleanupMode::Backup,
                        });
                    }
                } else {
                    self.detach_review(
                        previous,
                        app_name,
                        reboot_required,
                        rescan,
                        CleanupState::Idle,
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
                        cleanup,
                    });
                } else {
                    self.detach_review(previous, app_name, reboot_required, rescan, cleanup);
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
                        cleanup,
                    });
                } else {
                    self.detach_review(previous, app_name, reboot_required, rescan, cleanup);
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
                self.tasks.show_outcome(
                    TaskOutcome::new(
                        NoticeTone::Success,
                        strings.leftover_cleanup_done_title.clone(),
                        body,
                    )
                    .with_backups(),
                );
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
                self.tasks.show_outcome(TaskOutcome::new(
                    NoticeTone::Success,
                    strings.leftover_permanent_cleanup_done_title.clone(),
                    body,
                ));
            }
            Ok(CleanupOutcome::NothingToDo) => {
                self.clear_leftover_cache();
                self.detached_review = None;
                self.tasks.show_outcome(TaskOutcome::new(
                    NoticeTone::Info,
                    strings.leftover_cleanup_nothing_title.clone(),
                    strings.leftover_cleanup_nothing_body.clone(),
                ));
            }
            Ok(CleanupOutcome::Cancelled(cancellation)) => {
                let cleanup = CleanupState::Cancelled(cancellation);
                self.detach_review(leftovers, app_name, reboot_required, rescan, cleanup);
                let tone =
                    if cancellation.mode == CleanupMode::Permanent || !cancellation.rolled_back {
                        NoticeTone::Warning
                    } else {
                        NoticeTone::Info
                    };
                self.tasks.show_outcome(
                    TaskOutcome::new(
                        tone,
                        strings.leftover_cleanup_cancelled_title.clone(),
                        cleanup_cancelled_message(&cancellation, strings),
                    )
                    .with_review(),
                );
            }
            Err(error) => {
                let body = Strings::fill(&strings.leftover_cleanup_error, &[("detail", &error)]);
                self.detach_review(
                    leftovers,
                    app_name,
                    reboot_required,
                    rescan,
                    CleanupState::Failed(error),
                );
                self.tasks.show_outcome(
                    TaskOutcome::new(
                        NoticeTone::Error,
                        strings.leftover_cleanup_failed_title.clone(),
                        body,
                    )
                    .with_review(),
                );
            }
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

    fn begin_restore(&mut self, backup_id: String, cx: &mut Context<Self>) {
        let strings = self.locale.strings();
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
        match result {
            Ok(plan) => {
                self.modal = Some(Modal::RestoreConfirm {
                    plan,
                    overwrite: false,
                });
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

    fn set_restore_overwrite(&mut self, checked: bool, cx: &mut Context<Self>) {
        if let Some(Modal::RestoreConfirm { overwrite, .. }) = &mut self.modal {
            *overwrite = checked;
            cx.notify();
        }
    }

    fn confirm_restore(&mut self, cx: &mut Context<Self>) {
        let Some(Modal::RestoreConfirm { plan, overwrite }) = self.modal.take() else {
            return;
        };
        let backup_id = plan.manifest.id;
        let strings = self.locale.strings();
        self.modal = Some(Modal::Busy {
            title: strings.restore_running_title.clone(),
            message: strings.restore_running_body.clone(),
        });
        let actions = self.actions.clone();
        let task = cx
            .background_executor()
            .spawn(async move { actions.restore_backup(&backup_id, overwrite) });
        self._flow_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| view.finish_restore(result, cx));
        }));
        cx.notify();
    }

    fn finish_restore(&mut self, result: Result<RestoreReport, String>, cx: &mut Context<Self>) {
        let strings = self.locale.strings();
        match result {
            Ok(report) => {
                self.clear_leftover_cache();
                self.reload(cx);
                self.refresh_backups(cx);
                self.modal = Some(Modal::Notice {
                    tone: NoticeTone::Success,
                    title: strings.restore_success_title.clone(),
                    body: Strings::fill(
                        &strings.restore_success_body,
                        &[
                            ("count", &report.restored_count.to_string()),
                            ("overwritten", &report.overwritten_count.to_string()),
                        ],
                    ),
                    show_backups: false,
                });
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
        self.modal = Some(Modal::Busy {
            title: strings.delete_running_title.clone(),
            message: strings.delete_running_body.clone(),
        });
        let actions = self.actions.clone();
        let task_backup_id = backup_id.clone();
        let task = cx
            .background_executor()
            .spawn(async move { actions.delete_backup(&task_backup_id) });
        self._flow_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                view.finish_delete_backup(backup_id, result, cx);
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
                self.modal = Some(Modal::Notice {
                    tone: NoticeTone::Success,
                    title: strings.delete_success_title.clone(),
                    body: Strings::fill(&strings.delete_success_body, &[("id", &backup_id)]),
                    show_backups: false,
                });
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
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        let theme_icon = if cx.theme().is_dark() {
            IconName::Sun
        } else {
            IconName::Moon
        };
        TitleBar::new().child(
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
                                .disabled(self.modal.is_some())
                                .icon(theme_icon)
                                .tooltip(strings.toggle_theme.clone())
                                .accessibility_label(strings.toggle_theme.clone())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_theme(window, cx);
                                })),
                        )
                        .child(
                            Button::new("open-settings")
                                .ghost()
                                .small()
                                .disabled(self.modal.is_some())
                                .icon(IconName::Settings)
                                .tooltip(strings.settings_tooltip.clone())
                                .accessibility_label(strings.settings.clone())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_settings(window, cx);
                                })),
                        ),
                ),
        )
    }

    fn render_toolbar(
        &self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
            .bg(tokens.surface)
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
            .child(
                Checkbox::new("show-system-and-updates")
                    .label(strings.show_system_and_updates.clone())
                    .checked(self.filter.include_system_and_updates)
                    .on_click(cx.listener(|this, checked, _window, cx| {
                        this.set_include_system_and_updates(*checked, cx);
                    })),
            )
            .child(div().flex_1())
            .child(
                Button::new("scan-uninstalled")
                    .outline()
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
                Button::new("open-backups")
                    .outline()
                    .small()
                    .icon(IconName::ArchiveRestore)
                    .label(backup_label)
                    .tooltip(strings.backups_tooltip.clone())
                    .accessibility_label(strings.backups_tooltip.clone())
                    .on_click(cx.listener(|this, _, window, cx| this.open_backups(window, cx))),
            )
            .child(
                Button::new("refresh-list")
                    .outline()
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

    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let strings = self.locale.strings();
        let tokens = theme::tokens(cx);
        let modal = self.render_modal(strings, cx);
        let review_strip =
            (self.detached_review.is_some() && self.modal.is_none() && !self.tasks.has_bar())
                .then(|| self.render_review_strip(strings, cx));
        let task_bar = self
            .tasks
            .has_bar()
            .then(|| self.render_task_bar(strings, cx));
        v_flex()
            .id("unis-inventory")
            .key_context("UnisInventory")
            .test_support()
            .relative()
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.focus_search(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseModal, window, cx| {
                this.dismiss_modal(window, cx);
            }))
            .on_action(cx.listener(|this, _: &UninstallSelected, window, cx| {
                this.uninstall_selected(window, cx);
            }))
            .size_full()
            .bg(tokens.background)
            .text_color(tokens.text)
            .child(self.render_title_bar(strings, cx))
            .child(self.render_toolbar(strings, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child(self.render_content(strings, cx)),
            )
            .when_some(review_strip, |this, strip| this.child(strip))
            .when_some(task_bar, |this, bar| this.child(bar))
            .child(self.render_status_bar(strings, cx))
            .when_some(modal, |this, modal| this.child(modal))
    }

    fn render_content(&mut self, strings: &'static Strings, cx: &mut Context<Self>) -> AnyElement {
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
            .child(self.render_list_area(strings, cx))
            .child(self.render_details(strings, cx))
            .into_any_element()
    }

    fn render_list_area(
        &mut self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        let rows_count = self.table.read(cx).delegate().rows_count(cx);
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
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(rows_count == 0, |this| {
                        this.child(self.render_no_results(strings, cx))
                    })
                    .when(rows_count > 0, |this| {
                        this.child(
                            DataTable::new(&self.table)
                                .stripe(true)
                                .bordered(false)
                                .header_row_height(metrics::TABLE_HEADER_HEIGHT),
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
        state_view(
            IconName::LoaderCircle,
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
        state_view(
            IconName::Search,
            tokens.text_muted,
            &tokens,
            strings.no_results_title.clone(),
            strings.no_results_body.clone(),
        )
        .child(
            action_button(
                "clear-filters",
                strings.clear_filters.clone(),
                ActionTone::Secondary,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.clear_filters(window, cx);
            })),
        )
    }

    fn render_details(
        &mut self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        let selected = {
            let table = self.table.read(cx);
            table
                .selected_row()
                .and_then(|row| table.delegate().app_at(row))
                .cloned()
        };
        v_flex()
            .id("details-pane")
            .test_support()
            .w(metrics::DETAILS_WIDTH)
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
            .child(match selected {
                Some(app) => v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.render_app_details(strings, &app, cx))
                    .child(self.render_details_actions(strings, &app, cx))
                    .into_any_element(),
                None => self.render_details_empty(strings, cx).into_any_element(),
            })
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
        };
        let uninstall = app
            .uninstall_string
            .clone()
            .filter(|value| !value.trim().is_empty());
        let uninstall_fallback = match &app.source {
            AppSource::Msi { .. } => strings.msi_managed_uninstall.clone(),
            AppSource::Registry { .. } => unknown(),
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
                                strings.unknown.clone(),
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
        let app = app.clone();
        let accessibility_label =
            Strings::fill(&strings.uninstall_dialog_title, &[("app", &app.name)]);
        v_flex()
            .id("details-actions")
            .test_support()
            .flex_shrink_0()
            .w_full()
            .px(metrics::SPACE_4)
            .py(metrics::SPACE_3)
            .border_t_1()
            .border_color(tokens.border)
            .child(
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
                    })),
            )
    }

    fn render_modal(
        &self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let modal = self.modal.as_ref()?;
        let tokens = theme::tokens(cx);
        let tall_leftover_preview = matches!(
            modal,
            Modal::Leftovers { view, .. } if !view.read(cx).session().preview().is_empty()
        );
        let (width, card): (Pixels, AnyElement) = match modal {
            Modal::Settings => (px(560.), self.render_settings_modal(strings, &tokens, cx)),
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
            Modal::RestoreConfirm { plan, overwrite } => (
                px(580.),
                self.render_restore_confirm(plan, *overwrite, strings, &tokens, cx),
            ),
            Modal::DeleteBackupConfirm { backup } => (
                px(500.),
                self.render_delete_backup_confirm(backup, strings, &tokens, cx),
            ),
        };
        Some(
            div()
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
                .child(
                    div()
                        .id("modal-card")
                        .test_support()
                        .w(width)
                        .max_w(relative(0.94))
                        .when(tall_leftover_preview, |this| this.h(relative(0.88)))
                        .max_h(relative(0.92))
                        .min_h_0()
                        .overflow_hidden()
                        .rounded(metrics::RADIUS_LG)
                        .border_1()
                        .border_color(tokens.border)
                        .bg(tokens.surface)
                        .text_color(tokens.text)
                        .flex()
                        .flex_col()
                        .child(card),
                )
                .focus_trap("modal-backdrop", &self.modal_focus)
                .into_any_element(),
        )
    }

    fn render_settings_modal(
        &self,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = v_flex().w_full().gap(metrics::SPACE_4).child(
            div()
                .text_size(metrics::FONT_SM)
                .text_color(tokens.text_muted)
                .child(strings.settings_intro.clone()),
        );
        if let Some(error) = &self.settings_error {
            let template = match error.kind {
                SettingsErrorKind::Load => &strings.settings_load_error,
                SettingsErrorKind::Save => &strings.settings_save_error,
                SettingsErrorKind::Reset => &strings.settings_reset_error,
            };
            body = body.child(
                h_flex()
                    .id("settings-error")
                    .test_support()
                    .w_full()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.danger)
                    .bg(tokens.muted)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.danger),
                    )
                    .child(div().flex_1().min_w_0().text_size(metrics::FONT_SM).child(
                        Strings::fill(template, &[("detail", error.detail.as_str())]),
                    )),
            );
        }

        let language_controls = h_flex()
            .flex_wrap()
            .gap(metrics::SPACE_4)
            .child(
                Radio::new("settings-language-zh")
                    .label(strings.language_zh_cn.clone())
                    .checked(self.locale == Locale::ZhCn)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_language_preference(AppLanguage::ZhCn, window, cx);
                    })),
            )
            .child(
                Radio::new("settings-language-en")
                    .label(strings.language_en.clone())
                    .checked(self.locale == Locale::En)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_language_preference(AppLanguage::En, window, cx);
                    })),
            )
            .into_any_element();
        body = body.child(settings_section(
            strings.settings_language.clone(),
            strings.settings_language_hint.clone(),
            language_controls,
            tokens,
        ));

        let theme_controls = h_flex()
            .flex_wrap()
            .gap(metrics::SPACE_4)
            .child(
                Radio::new("settings-theme-system")
                    .label(strings.theme_system.clone())
                    .checked(self.settings.theme == ThemePreference::System)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_theme_preference(ThemePreference::System, window, cx);
                    })),
            )
            .child(
                Radio::new("settings-theme-light")
                    .label(strings.theme_light.clone())
                    .checked(self.settings.theme == ThemePreference::Light)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_theme_preference(ThemePreference::Light, window, cx);
                    })),
            )
            .child(
                Radio::new("settings-theme-dark")
                    .label(strings.theme_dark.clone())
                    .checked(self.settings.theme == ThemePreference::Dark)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_theme_preference(ThemePreference::Dark, window, cx);
                    })),
            )
            .into_any_element();
        body = body.child(settings_section(
            strings.settings_theme.clone(),
            strings.settings_theme_hint.clone(),
            theme_controls,
            tokens,
        ));

        let list_controls = Checkbox::new("settings-show-system-and-updates")
            .label(strings.show_system_and_updates.clone())
            .checked(self.settings.include_system_and_updates)
            .on_click(cx.listener(|this, checked, _window, cx| {
                this.set_include_system_and_updates(*checked, cx);
            }))
            .into_any_element();
        body = body.child(settings_section(
            strings.settings_list.clone(),
            strings.settings_show_system_hint.clone(),
            list_controls,
            tokens,
        ));

        let column_controls = h_flex()
            .w_full()
            .justify_end()
            .child(
                Button::new("settings-reset-columns")
                    .outline()
                    .xsmall()
                    .icon(IconName::RefreshCw)
                    .label(strings.settings_reset_columns.clone())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reset_column_widths(cx);
                    })),
            )
            .into_any_element();
        body = body.child(settings_section(
            strings.settings_columns.clone(),
            strings.settings_columns_hint.clone(),
            column_controls,
            tokens,
        ));

        let footer = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(metrics::SPACE_2)
            .child(
                Button::new("settings-reset")
                    .outline()
                    .small()
                    .label(strings.settings_reset.clone())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.reset_settings(window, cx);
                    })),
            )
            .child(
                Button::new("settings-done")
                    .primary()
                    .small()
                    .label(strings.settings_done.clone())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_modal(window, cx);
                    })),
            )
            .into_any_element();
        modal_frame(
            strings.settings.clone(),
            IconName::Settings,
            tokens.accent,
            tokens,
            true,
            strings.close.clone(),
            scroll_body(body.into_any_element(), tokens),
            footer,
            cx,
        )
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
                    .outline()
                    .small()
                    .label(strings.uninstall_cancel.clone())
                    .on_click(cx.listener(|this, _, window, cx| this.close_modal(window, cx))),
            )
            .child(
                Button::new("scan-dialog-start")
                    .outline()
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
            scroll_body(body.into_any_element(), tokens),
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
                .outline()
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
                .outline()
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
            scroll_body(body.into_any_element(), tokens),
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
            scroll_body(content, tokens),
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
                            ("safe", &summary.selected_safe.to_string()),
                            ("review", &summary.selected_review.to_string()),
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
            scroll_body(body.into_any_element(), tokens),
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
                        .child(
                            Icon::new(IconName::LoaderCircle)
                                .with_size(metrics::ICON_LG)
                                .text_color(tokens.text_muted),
                        )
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
                                .outline()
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
                                            .outline()
                                            .small()
                                            .icon(IconName::ArchiveRestore)
                                            .label(strings.backup_restore.clone())
                                            .tooltip(strings.backup_restore_tooltip.clone())
                                            .accessibility_label(
                                                strings.backup_restore_tooltip.clone(),
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.begin_restore(restore_id.clone(), cx);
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
                    .outline()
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
            scroll_body(body.into_any_element(), tokens),
            footer,
            cx,
        )
    }

    fn render_restore_confirm(
        &self,
        plan: &RestorePlan,
        overwrite: bool,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono_font = cx.theme().mono_font_family.clone();
        let conflicts = plan.conflict_count();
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
                &[("count", &plan.items.len().to_string())],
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
        let visible_items = plan.items.iter().take(5).collect::<Vec<_>>();
        let mut items_box = v_flex()
            .w_full()
            .gap(metrics::SPACE_1)
            .rounded(metrics::RADIUS_MD)
            .border_1()
            .border_color(tokens.border)
            .px(metrics::SPACE_3)
            .py(metrics::SPACE_2);
        for item in &visible_items {
            items_box = items_box.child(
                h_flex()
                    .items_center()
                    .gap(metrics::SPACE_2)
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
        let remaining = plan.items.len().saturating_sub(visible_items.len());
        if remaining > 0 {
            items_box = items_box.child(
                div()
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
                    .child(Strings::fill(
                        &strings.leftover_cleanup_more,
                        &[("count", &remaining.to_string())],
                    )),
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
        .disabled(conflicts > 0 && !overwrite)
        .on_click(cx.listener(|this, _, _, cx| this.confirm_restore(cx)));
        let footer = h_flex()
            .gap(metrics::SPACE_2)
            .child(
                Button::new("restore-back")
                    .outline()
                    .small()
                    .label(strings.back_to_backups.clone())
                    .on_click(cx.listener(|this, _, _, cx| this.back_to_backups(cx))),
            )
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
            scroll_body(body.into_any_element(), tokens),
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
                    .outline()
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
            scroll_body(body, tokens),
            footer,
            cx,
        )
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
            None => {}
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
        self.modal = Some(Modal::Leftovers {
            view: review.view,
            app_name: review.app_name,
            reboot_required: review.reboot_required,
            rescan: review.rescan,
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
                cleanup: review.cleanup,
            });
        } else {
            self.modal = Some(Modal::CleanupConfirm {
                view: review.view,
                app_name: review.app_name,
                reboot_required: review.reboot_required,
                rescan: review.rescan,
                mode: CleanupMode::Backup,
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
        }
        self.task_focus.focus(window, cx);
    }

    fn render_review_strip(&self, strings: &'static Strings, cx: &mut Context<Self>) -> AnyElement {
        let tokens = theme::tokens(cx);
        let Some(review) = &self.detached_review else {
            return div().into_any_element();
        };
        let title = Strings::fill(&strings.review_resume_title, &[("app", &review.app_name)]);
        h_flex()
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
            )
            .into_any_element()
    }

    fn render_task_bar(&self, strings: &'static Strings, cx: &mut Context<Self>) -> AnyElement {
        if let Some(outcome) = self.tasks.outcome() {
            return self.render_task_outcome(outcome, strings, cx);
        }
        if self.tasks.dock_visible() {
            return self.render_task_dock(strings, cx);
        }
        self.render_task_strip(strings, cx)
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
        let stage_body = self.render_task_stage(task.stage(), cancelling, strings, &tokens);
        let accent = if task.cancel_effect() == CancelEffect::CleanupPermanent {
            tokens.danger
        } else {
            tokens.accent
        };
        v_flex()
            .id("task-dock")
            .track_focus(&self.task_focus)
            .test_support()
            .h(metrics::TASK_DOCK_HEIGHT)
            .flex_shrink_0()
            .w_full()
            .overflow_hidden()
            .border_t_1()
            .border_color(tokens.border)
            .bg(tokens.surface)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .px(metrics::SPACE_4)
                    .pt(metrics::SPACE_3)
                    .child(
                        Icon::new(IconName::LoaderCircle)
                            .with_size(metrics::ICON_MD)
                            .text_color(accent),
                    )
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
                    .child(
                        Button::new(cancel_id)
                            .outline()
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
                    .when(details_open, |this| this.child(details)),
            )
            .into_any_element()
    }

    fn render_task_strip(&self, strings: &'static Strings, cx: &mut Context<Self>) -> AnyElement {
        let tokens = theme::tokens(cx);
        let Some(task) = self.tasks.active() else {
            return div().into_any_element();
        };
        let summary = task_strip_summary(task.stage(), task.is_cancelling(), strings);
        h_flex()
            .id("task-strip")
            .test_support()
            .h(metrics::TASK_STRIP_HEIGHT)
            .flex_shrink_0()
            .w_full()
            .items_center()
            .gap(metrics::SPACE_2)
            .px(metrics::SPACE_4)
            .border_t_1()
            .border_color(tokens.border)
            .bg(tokens.surface)
            .child(
                Icon::new(IconName::LoaderCircle)
                    .with_size(metrics::ICON_SM)
                    .text_color(tokens.accent),
            )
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
            )
            .into_any_element()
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
        v_flex()
            .id("task-outcome")
            .track_focus(&self.task_focus)
            .test_support()
            .h(metrics::TASK_DOCK_HEIGHT)
            .flex_shrink_0()
            .w_full()
            .overflow_hidden()
            .border_t_1()
            .border_color(tokens.border)
            .bg(tokens.surface)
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
                                    .child(actions),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_status_bar(
        &self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        let total = self.snapshot.as_ref().map_or(0, |apps| apps.len());
        let shown = self.table.read(cx).delegate().rows_count(cx);
        let hidden = self.snapshot.as_ref().map_or(0, |apps| {
            apps.iter()
                .filter(|app| app.system_component || app.is_update)
                .count()
        });
        let left = if self.loading && self.snapshot.is_none() {
            strings.status_loading.clone()
        } else {
            Strings::fill(
                &strings.status_counts,
                &[("shown", &shown.to_string()), ("total", &total.to_string())],
            )
        };
        let right = if self.error.is_some() && self.snapshot.is_some() {
            strings.status_error.clone()
        } else if self.filter.include_system_and_updates {
            strings.status_all_shown.clone()
        } else if hidden > 0 {
            Strings::fill(&strings.status_hidden, &[("count", &hidden.to_string())])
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
            .bg(tokens.surface)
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

fn apply_theme_preference(preference: ThemePreference, window: Option<&mut Window>, cx: &mut App) {
    match preference {
        ThemePreference::System => Theme::sync_system_appearance(window, cx),
        ThemePreference::Light => Theme::change(ThemeMode::Light, window, cx),
        ThemePreference::Dark => Theme::change(ThemeMode::Dark, window, cx),
    }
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
                .child(
                    Icon::new(IconName::LoaderCircle)
                        .with_size(metrics::ICON_MD)
                        .text_color(tokens.accent),
                )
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
        .child(
            div()
                .text_size(metrics::FONT_SM)
                .text_color(tokens.text_muted)
                .child(if cancelling {
                    strings.scan_progress_cancelling_body.clone()
                } else {
                    strings.scan_progress_body.clone()
                }),
        )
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
    }
}

fn task_cancel_button_id(stage: &TaskStage) -> &'static str {
    match stage {
        TaskStage::Scan(_) => "scan-progress-cancel",
        TaskStage::Uninstall { .. } => "uninstall-progress-cancel",
        TaskStage::Cleanup { .. } => "cleanup-progress-cancel",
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
    }
}

fn scroll_body(content: AnyElement, _tokens: &theme::Tokens) -> AnyElement {
    v_flex()
        .id("modal-scroll-body")
        .test_support()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(
            v_flex()
                .id("modal-scroll-area")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scrollbar()
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_4)
                .child(content),
        )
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

fn settings_section(
    title: String,
    hint: String,
    controls: AnyElement,
    tokens: &theme::Tokens,
) -> AnyElement {
    v_flex()
        .w_full()
        .gap(metrics::SPACE_2)
        .child(
            div()
                .text_size(metrics::FONT_SM)
                .font_semibold()
                .child(title),
        )
        .child(
            v_flex()
                .w_full()
                .gap(metrics::SPACE_2)
                .rounded(metrics::RADIUS_MD)
                .border_1()
                .border_color(tokens.border)
                .px(metrics::SPACE_3)
                .py(metrics::SPACE_3)
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(hint),
                )
                .child(controls),
        )
        .into_any_element()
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
    available_width: Option<Pixels>,
    snapshot: Arc<[InstalledApp]>,
    icons: Arc<BTreeMap<String, Arc<RenderImage>>>,
    rows: Vec<usize>,
    filter: AppFilter,
    sort: SortSpec,
    sort_explicit: bool,
}

impl AppTable {
    fn new(locale: Locale) -> Self {
        Self {
            locale,
            column_widths: ColumnWidths::default(),
            available_width: None,
            snapshot: Arc::from(Vec::new().into_boxed_slice()),
            icons: Arc::new(BTreeMap::new()),
            rows: Vec::new(),
            filter: AppFilter::new(),
            sort: SortSpec::default(),
            sort_explicit: false,
        }
    }

    fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
    }

    fn set_column_widths(&mut self, widths: ColumnWidths) {
        self.column_widths = widths.clamped();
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

    fn replace_snapshot(&mut self, snapshot: Arc<[InstalledApp]>, filter: AppFilter) {
        self.snapshot = snapshot;
        self.filter = filter;
        self.rebuild_rows();
    }

    fn set_filter(&mut self, filter: AppFilter) {
        self.filter = filter;
        self.rebuild_rows();
    }

    fn rebuild_rows(&mut self) {
        self.rows = query_app_indices(&self.snapshot, &self.filter, self.sort);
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

    fn set_sort(&mut self, key: AppSortKey, direction: SortDirection) {
        self.sort = SortSpec::new(key, direction);
        self.sort_explicit = true;
        self.rebuild_rows();
    }

    fn reset_sort(&mut self) {
        self.sort = SortSpec::default();
        self.sort_explicit = false;
        self.rebuild_rows();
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
        let strings = self.locale.strings();
        let missing = || strings.table_missing.clone();
        Some(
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
            .into(),
        )
    }
}

impl TableDelegate for AppTable {
    fn columns_count(&self, _: &App) -> usize {
        COLUMNS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        let strings = self.locale.strings();
        let key = COLUMNS.get(col).copied().unwrap_or(AppSortKey::Name);
        let sort = self.sort_indicator(key);
        match col {
            0 => Column::new("name", strings.col_name.clone())
                .width(self.column_width(0))
                .min_width(metrics::COL_NAME_MIN)
                .max_width(metrics::COL_NAME_MAX)
                .sort(sort),
            1 => Column::new("publisher", strings.col_publisher.clone())
                .width(self.column_width(1))
                .min_width(metrics::COL_PUBLISHER_MIN)
                .max_width(metrics::COL_PUBLISHER_MAX)
                .sort(sort),
            2 => Column::new("version", strings.col_version.clone())
                .width(self.column_width(2))
                .min_width(metrics::COL_VERSION_MIN)
                .max_width(metrics::COL_VERSION_MAX)
                .sort(sort),
            3 => Column::new("size", strings.col_size.clone())
                .width(self.column_width(3))
                .min_width(metrics::COL_SIZE_MIN)
                .max_width(metrics::COL_SIZE_MAX)
                .sort(sort),
            _ => Column::new("install_date", strings.col_install_date.clone())
                .width(self.column_width(4))
                .min_width(metrics::COL_INSTALL_DATE_MIN)
                .max_width(metrics::COL_INSTALL_DATE_MAX)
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
        let Some(key) = COLUMNS.get(col_ix).copied() else {
            return;
        };
        match sort {
            ColumnSort::Ascending => self.set_sort(key, SortDirection::Ascending),
            ColumnSort::Descending => self.set_sort(key, SortDirection::Descending),
            ColumnSort::Default => self.reset_sort(),
        }
        cx.notify();
    }

    fn row_key(&self, row_ix: usize, _: &App) -> Option<SelectionKey> {
        self.rows
            .get(row_ix)
            .map(|&snapshot_index| SelectionKey::from(snapshot_index as u64 + 1))
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        self.cell_text(row, col)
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
        let tokens = theme::tokens(cx);
        let strings = self.locale.strings();
        match col {
            0 => h_flex()
                .items_center()
                .gap(metrics::SPACE_2)
                .min_w_0()
                .child(app_icon(
                    &app.name,
                    self.icons.get(&app.id),
                    metrics::AVATAR_SM,
                    cx,
                ))
                .child(div().min_w_0().flex_1().truncate().child(app.name.clone()))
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
            _ => div()
                .w_full()
                .truncate()
                .child(self.cell_text(row, col).unwrap_or_default())
                .into_any_element(),
        }
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        div().id(("app-row", row_ix))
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
    cx.bind_keys([
        KeyBinding::new(focus_search, FocusSearch, Some("UnisInventory")),
        KeyBinding::new("escape", CloseModal, Some("UnisInventory")),
        KeyBinding::new("escape", CloseModal, Some("UnisModal")),
        KeyBinding::new("delete", UninstallSelected, Some("UnisInventory")),
    ]);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::px;
    use unis_core::{
        AppSource, ColumnWidths, INSTALL_DATE_COLUMN_MIN_WIDTH, InstallScope, InstalledApp,
        NAME_COLUMN_MIN_WIDTH, PUBLISHER_COLUMN_MIN_WIDTH, SIZE_COLUMN_MIN_WIDTH,
        VERSION_COLUMN_MIN_WIDTH,
    };

    use super::{AppFilter, AppSortKey, AppTable, Locale, SortDirection, fit_column_widths};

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
            include_system_and_updates: true,
        });
        assert_eq!(table.rows.len(), 1);
        assert_eq!(table.app_id_at(0), Some("system"));

        table.set_filter(AppFilter {
            query: String::new(),
            include_system_and_updates: false,
        });
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.row_of_id("big"), Some(0));
        assert_eq!(table.row_of_id("system"), None);

        table.reset_sort();
        assert_eq!(table.app_id_at(0), Some("small"));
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
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use gpui_kit::component::{ActiveTheme as _, table::TableDelegate as _};
    use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
    use gpui_kit::{
        Focusable as _, MouseButton, Pixels, ScrollDelta, TestAppContext, TextAlign, point, px,
        size,
    };
    use parking_lot::Mutex;
    use unis_app::{
        AppIcon, CleanupCancellation, CleanupMode, CleanupOutcome, CleanupPhase, CleanupProgress,
        LeftoverPreviewSession, LeftoverScanPhase, LeftoverScanProgress, LeftoverSnapshotSession,
        RestorePlan, RestorePlanItem, RestoreReport,
    };
    use unis_core::{
        AppLanguage, AppSource, BackupEntry, BackupManifest, BackupPayload, BackupSummary,
        ClassifiedLeftover, ColumnWidths, ExitOutcome, InstallScope, InstalledApp,
        LeftoverCandidate, LeftoverClass, LeftoverReason, LeftoverReport, LeftoverSource,
        LeftoverTarget, OwnershipEvidence, PathFacts, PlannedUninstallCommand, RegistryHive,
        RegistryKeyRef, RegistryView, ThemePreference, UiSettings, UninstallMode, UninstallPlan,
        UninstallResult, UninstallSnapshot,
    };

    use crate::actions::{AppActions, ScanActionError, UninstallProgress};
    use crate::theme::metrics;

    use super::{
        AppTable, CancelEffect, CleanupState, IconSource, InventorySource, InventoryView,
        LeftoverRescan, Locale, Modal, NoopIconSource, NoticeTone, ScanRetry, SettingsBackend,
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
        scan: Result<LeftoverPreviewSession, ScanActionError>,
        scan_queue: VecDeque<Result<LeftoverPreviewSession, ScanActionError>>,
        cleaned: Vec<Vec<LeftoverTarget>>,
        clean: Result<CleanupOutcome, String>,
        backups: Result<Vec<BackupSummary>, String>,
        restore_plan: Result<RestorePlan, String>,
        restore: Result<RestoreReport, String>,
        delete: Result<(), String>,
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
                    scan: Ok(leftover_session()),
                    scan_queue: VecDeque::new(),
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
                    delete: Ok(()),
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

        fn set_delete_result(&self, result: Result<(), String>) {
            self.state.lock().delete = result;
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

        fn delete_backup(&self, backup_id: &str) -> Result<(), String> {
            let mut state = self.state.lock();
            state.calls.push(format!("delete:{backup_id}"));
            state.delete.clone()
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
    fn shows_system_items_when_the_filter_is_enabled(cx: &mut TestAppContext) {
        let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| {
            window.click("show-system-and-updates", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            assert!(view.filter.include_system_and_updates);
            let table = view.table.read(cx);
            assert_eq!(table.delegate().rows_count(cx), 4);
            assert_eq!(table.delegate().app_id_at(2), Some("update"));
            assert_eq!(table.delegate().app_id_at(3), Some("system"));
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
            assert!(view.filter.include_system_and_updates);
            let table = view.table.read(cx);
            assert_eq!(table.delegate().rows_count(cx), 4);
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
    fn settings_dialog_updates_persists_and_resets_preferences(cx: &mut TestAppContext) {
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
            window.click("open-settings", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::Settings)));
        });
        cx.update(|window, _| {
            for id in [
                "settings-language-zh",
                "settings-language-en",
                "settings-theme-system",
                "settings-theme-light",
                "settings-theme-dark",
                "settings-show-system-and-updates",
                "settings-reset-columns",
                "settings-reset",
                "settings-done",
            ] {
                assert!(window.try_find(id).is_some(), "{id} is missing");
            }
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
            window.click("settings-theme-dark", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert!(cx.theme().is_dark()));
        assert_eq!(
            backend.last_saved().map(|settings| settings.theme),
            Some(ThemePreference::Dark)
        );

        cx.update(|window, cx| {
            window.click("settings-show-system-and-updates", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, cx| {
            assert!(view.filter.include_system_and_updates);
            assert_eq!(view.table.read(cx).delegate().rows_count(cx), 4);
        });
        assert_eq!(
            backend
                .last_saved()
                .map(|settings| settings.include_system_and_updates),
            Some(true)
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
            assert!(!view.filter.include_system_and_updates);
            assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
            assert!(matches!(view.modal, Some(Modal::Settings)));
            assert!(view.settings_error.is_none());
        });
        assert_eq!(backend.resets(), 1);

        cx.update(|window, cx| {
            window.click("settings-done", cx);
            window.render_frame(cx);
        });
        cx.update(|window, cx| {
            view.read_with(cx, |view, cx| {
                assert!(view.modal.is_none());
                assert!(view.search.read(cx).focus_handle(cx).is_focused(window));
            });
        });
    }

    #[gpui_kit::test]
    fn title_bar_and_toolbar_changes_are_saved(cx: &mut TestAppContext) {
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

        cx.update(|window, cx| {
            window.click("show-system-and-updates", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            backend
                .last_saved()
                .map(|settings| settings.include_system_and_updates),
            Some(true)
        );
        cx.update(|window, cx| {
            window.click("show-system-and-updates", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, cx| {
            assert!(!view.filter.include_system_and_updates);
            assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
        });
        assert_eq!(
            backend
                .last_saved()
                .map(|settings| settings.include_system_and_updates),
            Some(false)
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
            window.click("open-settings", cx);
            window.render_frame(cx);
        });
        cx.update(|window, _| assert!(window.try_find("settings-error").is_some()));
        cx.update(|window, cx| {
            window.click("modal-close", cx);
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
            window.click("open-settings", cx);
            window.render_frame(cx);
        });
        cx.update(|window, _| assert!(window.try_find("settings-error").is_some()));

        backend.set_save_error(None);
        cx.update(|window, cx| {
            window.click("settings-theme-light", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, cx| {
            assert_eq!(view.settings.theme, ThemePreference::Light);
            assert!(view.settings_error.is_none());
            assert!(matches!(view.modal, Some(Modal::Settings)));
            assert!(view.table.read(cx).delegate().rows_count(cx) == 2);
        });
    }

    #[gpui_kit::test]
    fn escape_closes_settings_and_traps_focus(cx: &mut TestAppContext) {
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
            window.click("open-settings", cx);
            window.render_frame(cx);
        });
        for _ in 0..8 {
            cx.simulate_keystrokes("tab");
        }
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(
                !view
                    .read(cx)
                    .search
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window),
                "focus must not escape to the background while settings are open"
            );
        });
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            view.read_with(cx, |view, cx| {
                assert!(view.modal.is_none());
                assert!(view.search.read(cx).focus_handle(cx).is_focused(window));
            });
        });
    }

    #[gpui_kit::test]
    fn settings_dialog_fits_at_supported_scales(cx: &mut TestAppContext) {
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
            window.click("open-settings", cx);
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
                    let card = window.find("modal-card").bounds();
                    assert!(card.origin.x >= px(0.) && card.origin.y >= px(0.));
                    assert!(card.origin.x + card.size.width <= px(901.));
                    assert!(card.origin.y + card.size.height <= px(561.));
                    for id in [
                        "settings-language-en",
                        "settings-language-zh",
                        "settings-theme-system",
                        "settings-reset",
                        "settings-done",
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
                });
            }
        }
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::Settings)));
        });
    }

    #[gpui_kit::test]
    fn short_settings_dialog_scrolls_to_reach_the_column_reset(cx: &mut TestAppContext) {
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
            window.click("open-settings", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| {
            let card = window.find("modal-card").bounds();
            let reset = window.find("settings-reset-columns").bounds();
            assert!(
                reset.origin.y + reset.size.height > card.origin.y + card.size.height,
                "the column reset starts below the folded settings body: {reset:?} vs {card:?}"
            );
            window.scroll(
                "modal-scroll-body",
                ScrollDelta::Pixels(point(px(0.), px(-600.))),
                cx,
            );
            window.render_frame(cx);
        });
        cx.update(|window, cx| {
            let card = window.find("modal-card").bounds();
            let reset = window.find("settings-reset-columns").bounds();
            assert!(
                reset.origin.y + reset.size.height <= card.origin.y + card.size.height,
                "scrolling reveals the column reset: {reset:?} vs {card:?}"
            );
            window.click("settings-reset-columns", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            backend.last_saved().map(|settings| settings.column_widths),
            Some(ColumnWidths::default())
        );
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
        actions.push_scan_action_result(Err(ScanActionError::Cancelled(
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
            _ => panic!("expected cancelled cleanup rescan to return to preview"),
        });
        cx.update(|window, _| {
            assert!(window.try_find("leftover-scan-cancelled").is_some());
            assert!(window.try_find("leftover-cleanup-confirm").is_none());
        });
        let calls = actions.calls();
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
    fn manual_leftover_scan_rescans_before_cleanup(cx: &mut TestAppContext) {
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
            2
        );
        assert!(!calls.iter().any(|call| call == "clean"));
    }

    #[gpui_kit::test]
    fn manual_leftover_scan_caches_normalized_targets_and_rescans(cx: &mut TestAppContext) {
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
            vec!["scan_target:Contoso".to_string()],
            "a cached target scan must not hit the backend again"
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
                    "cached results reopen the same review with the user's selection"
                );
            }
            _ => panic!("expected cached manual leftover preview"),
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

        open_scan_from_toolbar(cx);
        submit_manual_scan(cx, "Fabrikam Viewer");
        assert_eq!(
            scan_target_calls(&actions),
            vec![
                "scan_target:Contoso".to_string(),
                "scan_target:contoso".to_string(),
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
            2,
            "cleanup must rescan the backend instead of trusting the cache"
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
            3,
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
    fn global_leftover_scan_rescans_globally_before_cleanup(cx: &mut TestAppContext) {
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
        view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers {
                view: preview,
                rescan,
                ..
            }) => {
                assert!(matches!(rescan, LeftoverRescan::Global));
                assert_eq!(preview.read(cx).session().summary().selected_count, 2);
            }
            _ => panic!("expected global leftover preview"),
        });

        let kept = PathBuf::from(r"C:\Users\Contoso\AppData\Local\OldApp");
        actions.push_scan_result(Ok(global_leftover_session_filtered(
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
            2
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
        view.read_with(cx, |view, cx| {
            let Some(Modal::Leftovers { view: preview, .. }) = &view.modal else {
                panic!("expected leftovers preview");
            };
            assert_eq!(preview.read(cx).session().summary().selected_count, 3);
        });

        let install_folder = PathBuf::from(r"C:\Program Files\Contoso");
        let review_folder = PathBuf::from(r"C:\Users\Contoso\AppData\Local\Contoso");
        actions.push_scan_result(Ok(leftover_session_filtered(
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
            2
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
        actions.push_scan_result(Ok(leftover_session_filtered(|_| false)));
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
                .filter(|call| call.as_str() == "scan:contoso:baseline")
                .count(),
            2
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
        actions.push_scan_result(Err("Contoso registry is busy".to_string()));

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
        let protected = PathBuf::from(r"C:\Program Files\Contoso\link");
        actions.push_scan_result(Ok(leftover_session_filtered(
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
                .filter(|call| call.as_str() == "scan:contoso:baseline")
                .count(),
            2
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
        for id in ["language-toggle", "theme-toggle", "open-settings"] {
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
            window.click("open-settings", cx);
            window.render_frame(cx);
        });
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                assert_dialog_keeps_title_bar_clear(
                    window,
                    &format!("settings above a running task at {scale}x"),
                    metrics::TASK_DOCK_HEIGHT,
                );
            });
        }
        view.read_with(cx, |view, _| {
            assert!(matches!(view.modal, Some(Modal::Settings)));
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
            Some(Modal::RestoreConfirm { plan, overwrite }) => {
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
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::Notice {
                tone, title, body, ..
            }) => {
                assert_eq!(*tone, NoticeTone::Success);
                assert_eq!(title, "Restore complete");
                assert!(body.contains("overwrote 1"), "body: {body}");
            }
            _ => panic!("expected restore success notice"),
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
            assert!(matches!(
                view.modal,
                Some(Modal::Notice {
                    tone: NoticeTone::Success,
                    ..
                })
            ));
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
        view.read_with(cx, |view, _| match &view.modal {
            Some(Modal::Notice { tone, title, .. }) => {
                assert_eq!(*tone, NoticeTone::Success);
                assert_eq!(title, "Backup deleted");
            }
            _ => panic!("expected delete success notice"),
        });
        assert!(
            actions
                .calls()
                .contains(&"delete:1700000100-fabrikam".to_string())
        );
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
        let (last_range, last_scroll) = view.read_with(cx, |view, cx| match &view.modal {
            Some(Modal::Leftovers { view: preview, .. }) => {
                let preview = preview.read(cx);
                (preview.visible_row_range(), preview.scroll_top())
            }
            _ => panic!("expected the global review"),
        });
        assert_eq!(last_range.end, ITEM_COUNT + 1);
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
                    CleanupState::Idle,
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
                    Locale::ZhCn => {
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
}
