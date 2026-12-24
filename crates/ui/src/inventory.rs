//! Installed-application list, search, sorting, and details view.

use std::collections::BTreeMap;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, SelectionKey, Sizable as _, Theme, ThemeMode,
    TitleBar,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
    status_bar::StatusBar,
    table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use unis_app::AppIcon;
use unis_core::{
    AppFilter, AppSortKey, AppSource, InstallScope, InstalledApp, SortDirection, SortSpec,
    query_app_indices,
};

use crate::components::{app_icon, flag_badge, pane_heading, pill, state_icon};
use crate::format::{format_install_date, format_size_kb};
use crate::i18n::{Locale, Strings};
use crate::theme::{self, metrics};

actions!(unis_inventory, [FocusSearch]);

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

/// Main window content: toolbar, virtualized list, details, and status bar.
pub struct InventoryView {
    locale: Locale,
    source: Arc<dyn InventorySource>,
    icon_source: Arc<dyn IconSource>,
    search: Entity<InputState>,
    table: Entity<TableState<AppTable>>,
    snapshot: Option<Arc<[InstalledApp]>>,
    icons: Arc<BTreeMap<String, Arc<RenderImage>>>,
    filter: AppFilter,
    selected_id: Option<String>,
    loading: bool,
    error: Option<String>,
    generation: u64,
    icon_generation: u64,
    _load_task: Option<Task<()>>,
    _icon_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl InventoryView {
    /// Create the production view backed by the real system inventory.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_sources(
            window,
            cx,
            Arc::new(SystemInventorySource),
            Arc::new(SystemIconSource),
            Locale::preferred(),
        )
    }

    pub(crate) fn new_with_sources(
        window: &mut Window,
        cx: &mut Context<Self>,
        source: Arc<dyn InventorySource>,
        icon_source: Arc<dyn IconSource>,
        locale: Locale,
    ) -> Self {
        let strings = locale.strings();
        let search = cx
            .new(|cx| InputState::new(window, cx).placeholder(strings.search_placeholder.clone()));
        let table = cx.new(|cx| {
            TableState::new(AppTable::new(locale), window, cx)
                .sortable(true)
                .col_movable(false)
                .col_resizable(true)
        });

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
                _ => {}
            },
        );

        let mut view = Self {
            locale,
            source,
            icon_source,
            search,
            table,
            snapshot: None,
            icons: Arc::new(BTreeMap::new()),
            filter: AppFilter::new(),
            selected_id: None,
            loading: false,
            error: None,
            generation: 0,
            icon_generation: 0,
            _load_task: None,
            _icon_task: None,
            _subscriptions: vec![search_subscription, table_subscription],
        };
        view.reload(cx);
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

    fn toggle_locale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.locale = self.locale.toggled();
        let placeholder = self.locale.strings().search_placeholder.clone();
        self.search.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
        });
        let locale = self.locale;
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_locale(locale);
            table.refresh(cx);
        });
        cx.notify();
    }

    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = if cx.theme().is_dark() {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        Theme::change(next, Some(window), cx);
        cx.notify();
    }

    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.query.clear();
        self.filter.include_system_and_updates = false;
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
                                .icon(theme_icon)
                                .tooltip(strings.toggle_theme.clone())
                                .accessibility_label(strings.toggle_theme.clone())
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
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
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
                        this.filter.include_system_and_updates = *checked;
                        this.rebuild_rows(cx);
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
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
        v_flex()
            .id("unis-inventory")
            .key_context("UnisInventory")
            .test_support()
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.focus_search(window, cx);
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
            .child(self.render_status_bar(strings, cx))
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
                                .header_row_height(px(34.)),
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
        v_flex()
            .flex_1()
            .size_full()
            .items_center()
            .justify_center()
            .gap(metrics::SPACE_2)
            .child(
                Icon::new(IconName::LoaderCircle)
                    .with_size(metrics::ICON_XL)
                    .text_color(tokens.text_muted),
            )
            .child(
                div()
                    .text_size(metrics::FONT_LG)
                    .font_semibold()
                    .child(strings.loading_title.clone()),
            )
            .child(
                div()
                    .text_size(metrics::FONT_MD)
                    .text_color(tokens.text_muted)
                    .child(strings.loading_body.clone()),
            )
    }

    fn render_error_state(
        &mut self,
        strings: &'static Strings,
        error: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        v_flex()
            .flex_1()
            .size_full()
            .items_center()
            .justify_center()
            .gap(metrics::SPACE_2)
            .px(metrics::SPACE_6)
            .child(state_icon(
                IconName::CircleAlert,
                tokens.danger,
                metrics::ICON_XL,
            ))
            .child(
                div()
                    .text_size(metrics::FONT_LG)
                    .font_semibold()
                    .child(strings.error_title.clone()),
            )
            .child(
                div()
                    .max_w(px(440.))
                    .text_center()
                    .text_size(metrics::FONT_MD)
                    .text_color(tokens.text_muted)
                    .child(strings.error_body.clone()),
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
                Button::new("retry-load")
                    .primary()
                    .small()
                    .label(strings.retry.clone())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reload(cx);
                    })),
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
                Button::new("retry-banner")
                    .ghost()
                    .xsmall()
                    .label(strings.retry.clone())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reload(cx);
                    })),
            )
    }

    fn render_empty_state(
        &self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        v_flex()
            .size_full()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(metrics::SPACE_2)
            .px(metrics::SPACE_6)
            .child(state_icon(
                IconName::Package,
                tokens.text_muted,
                metrics::ICON_XL,
            ))
            .child(
                div()
                    .text_size(metrics::FONT_LG)
                    .font_semibold()
                    .child(strings.empty_title.clone()),
            )
            .child(
                div()
                    .max_w(px(440.))
                    .text_center()
                    .text_size(metrics::FONT_MD)
                    .text_color(tokens.text_muted)
                    .child(strings.empty_body.clone()),
            )
    }

    fn render_no_results(
        &mut self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tokens = theme::tokens(cx);
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(metrics::SPACE_2)
            .px(metrics::SPACE_6)
            .child(state_icon(
                IconName::Search,
                tokens.text_muted,
                metrics::ICON_XL,
            ))
            .child(
                div()
                    .text_size(metrics::FONT_LG)
                    .font_semibold()
                    .child(strings.no_results_title.clone()),
            )
            .child(
                div()
                    .max_w(px(400.))
                    .text_center()
                    .text_size(metrics::FONT_MD)
                    .text_color(tokens.text_muted)
                    .child(strings.no_results_body.clone()),
            )
            .child(
                Button::new("clear-filters")
                    .outline()
                    .small()
                    .label(strings.clear_filters.clone())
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
                    .h(px(40.))
                    .border_b_1()
                    .border_color(tokens.border)
                    .child(pane_heading(strings.details_title.clone(), cx)),
            )
            .child(match selected {
                Some(app) => self
                    .render_app_details(strings, &app, cx)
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
        v_flex()
            .flex_1()
            .size_full()
            .items_center()
            .justify_center()
            .gap(metrics::SPACE_2)
            .px(metrics::SPACE_5)
            .child(state_icon(
                IconName::Info,
                tokens.text_muted,
                metrics::ICON_LG,
            ))
            .child(
                div()
                    .text_size(metrics::FONT_MD)
                    .font_semibold()
                    .child(strings.details_empty_title.clone()),
            )
            .child(
                div()
                    .text_center()
                    .text_size(metrics::FONT_SM)
                    .text_color(tokens.text_muted)
                    .child(strings.details_empty_body.clone()),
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
        let uninstall = match (&app.uninstall_string, &app.source) {
            (Some(command), _) => command.clone(),
            (None, AppSource::Msi { .. }) => strings.msi_managed_uninstall.clone(),
            (None, AppSource::Registry { .. }) => unknown(),
        };
        let quiet_uninstall = app.quiet_uninstall_string.clone().unwrap_or_else(unknown);
        let install_location = app
            .install_location
            .as_ref()
            .map(|path| path.display().to_string());

        v_flex()
            .id("app-details-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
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
                    .gap(metrics::SPACE_3)
                    .child(detail_field(
                        strings.detail_version.clone(),
                        version,
                        &tokens,
                    ))
                    .child(detail_field(strings.detail_size.clone(), size, &tokens))
                    .child(detail_field(
                        strings.detail_install_date.clone(),
                        install_date,
                        &tokens,
                    ))
                    .child(detail_field(
                        strings.detail_install_location.clone(),
                        code_or_unknown(
                            install_location.as_deref(),
                            &strings.unknown,
                            &mono_font,
                            &tokens,
                        ),
                        &tokens,
                    ))
                    .child(detail_field(
                        strings.detail_uninstall_command.clone(),
                        code_value(uninstall, &mono_font, &tokens),
                        &tokens,
                    ))
                    .child(detail_field(
                        strings.detail_quiet_uninstall_command.clone(),
                        code_value(quiet_uninstall, &mono_font, &tokens),
                        &tokens,
                    )),
            )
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
                div()
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
                    .child(right),
            )
    }
}

impl Render for InventoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render(window, cx)
    }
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

fn code_or_unknown(
    value: Option<&str>,
    unknown: &str,
    mono_font: &SharedString,
    tokens: &theme::Tokens,
) -> AnyElement {
    match value {
        Some(value) => code_value(value.to_string(), mono_font, tokens),
        None => div()
            .text_size(metrics::FONT_MD)
            .text_color(tokens.text_muted)
            .child(unknown.to_string())
            .into_any_element(),
    }
}

fn code_value(value: String, mono_font: &SharedString, tokens: &theme::Tokens) -> AnyElement {
    div()
        .w_full()
        .rounded(metrics::RADIUS_SM)
        .bg(tokens.muted)
        .px(metrics::SPACE_2)
        .py(metrics::SPACE_1)
        .font_family(mono_font.clone())
        .text_size(metrics::FONT_SM)
        .text_color(tokens.text)
        .child(value)
        .into_any_element()
}

const COLUMNS: [AppSortKey; 5] = [
    AppSortKey::Name,
    AppSortKey::Publisher,
    AppSortKey::Version,
    AppSortKey::Size,
    AppSortKey::InstallDate,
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
                .width(metrics::COL_NAME)
                .min_width(metrics::COL_NAME_MIN)
                .sort(sort),
            1 => Column::new("publisher", strings.col_publisher.clone())
                .width(metrics::COL_PUBLISHER)
                .min_width(metrics::COL_PUBLISHER_MIN)
                .sort(sort),
            2 => Column::new("version", strings.col_version.clone())
                .width(metrics::COL_VERSION)
                .min_width(metrics::COL_VERSION_MIN)
                .sort(sort),
            3 => Column::new("size", strings.col_size.clone())
                .width(metrics::COL_SIZE)
                .min_width(metrics::COL_SIZE_MIN)
                .text_right()
                .sort(sort),
            _ => Column::new("install_date", strings.col_install_date.clone())
                .width(metrics::COL_INSTALL_DATE)
                .min_width(metrics::COL_INSTALL_DATE_MIN)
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
            3 => div()
                .w_full()
                .text_right()
                .child(self.cell_text(row, col).unwrap_or_default())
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
    cx.bind_keys([KeyBinding::new(
        focus_search,
        FocusSearch,
        Some("UnisInventory"),
    )]);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use unis_core::{AppSource, InstallScope, InstalledApp};

    use super::{AppFilter, AppSortKey, AppTable, Locale, SortDirection};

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

    use gpui_kit::component::{ActiveTheme as _, table::TableDelegate as _};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Focusable as _, TestAppContext, px, size};
    use parking_lot::Mutex;
    use unis_app::AppIcon;
    use unis_core::{AppSource, InstallScope, InstalledApp, RegistryHive, RegistryView};

    use super::{
        IconSource, InventorySource, InventoryView, Locale, NoopIconSource, bind_keys,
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
            });
        }
        view.read_with(cx, |view, cx| {
            assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
        });
    }
}
