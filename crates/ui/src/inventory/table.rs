//! Virtualized installed-application table delegate and column sizing.

use super::*;

pub(super) const COLUMNS: [AppSortKey; 5] = [
    AppSortKey::Name,
    AppSortKey::Publisher,
    AppSortKey::Version,
    AppSortKey::Size,
    AppSortKey::InstallDate,
];

pub(super) const COLUMN_LIMITS: [(u16, u16); 5] = [
    (NAME_COLUMN_MIN_WIDTH, NAME_COLUMN_MAX_WIDTH),
    (PUBLISHER_COLUMN_MIN_WIDTH, PUBLISHER_COLUMN_MAX_WIDTH),
    (VERSION_COLUMN_MIN_WIDTH, VERSION_COLUMN_MAX_WIDTH),
    (SIZE_COLUMN_MIN_WIDTH, SIZE_COLUMN_MAX_WIDTH),
    (INSTALL_DATE_COLUMN_MIN_WIDTH, INSTALL_DATE_COLUMN_MAX_WIDTH),
];

pub(super) fn texture_from_icon(icon: &AppIcon) -> Option<Arc<RenderImage>> {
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
    pub(super) locale: Locale,
    pub(super) column_widths: ColumnWidths,
    pub(super) visible_columns: VisibleColumns,
    pub(super) available_width: Option<Pixels>,
    pub(super) snapshot: Arc<[InstalledApp]>,
    pub(super) icons: Arc<BTreeMap<String, Arc<RenderImage>>>,
    pub(crate) rows: Vec<usize>,
    pub(super) filter: AppFilter,
    pub(super) sort: SortSpec,
    pub(super) sort_explicit: bool,
    pub(super) row_entries: HashMap<String, Instant>,
    pub(super) pending_row_entries: HashMap<String, Instant>,
    pub(super) last_visible_ids: Vec<String>,
    pub(super) current_visible_ids: Vec<String>,
    pub(super) selected_id: Option<String>,
    pub(crate) pending_context_menu: Option<(InstalledApp, Point<Pixels>)>,
}

impl AppTable {
    pub(super) fn new(locale: Locale) -> Self {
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

    pub(super) fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
    }

    pub(super) fn set_column_widths(&mut self, widths: ColumnWidths) {
        self.column_widths = widths.clamped();
    }

    pub(super) fn set_visible_columns(&mut self, visible: VisibleColumns) {
        self.visible_columns = visible;
    }

    pub(super) fn active_column_indices(&self) -> Vec<usize> {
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

    pub(super) fn logical_column(&self, display_col: usize) -> usize {
        self.active_column_indices()
            .get(display_col)
            .copied()
            .unwrap_or(0)
    }

    pub(super) fn set_available_width(&mut self, width: Option<Pixels>) -> bool {
        if self.available_width == width {
            return false;
        }
        let before = self.display_column_widths();
        self.available_width = width;
        self.display_column_widths() != before
    }

    pub(super) fn display_column_widths(&self) -> ColumnWidths {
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
    pub(super) fn preferred_widths_after_resize(&self, reported: ColumnWidths) -> ColumnWidths {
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

    pub(super) fn set_icons(&mut self, icons: Arc<BTreeMap<String, Arc<RenderImage>>>) {
        self.icons = icons;
    }

    #[cfg(test)]
    pub(super) fn replace_snapshot(&mut self, snapshot: Arc<[InstalledApp]>, filter: AppFilter) {
        self.replace_snapshot_with_motion(
            snapshot,
            filter,
            theme::motion_spec(EffectiveMotion::Off),
            Instant::now(),
        );
    }

    pub(super) fn replace_snapshot_with_motion(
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
    pub(super) fn set_filter(&mut self, filter: AppFilter) {
        self.set_filter_with_motion(
            filter,
            theme::motion_spec(EffectiveMotion::Off),
            Instant::now(),
        );
    }

    pub(super) fn set_filter_with_motion(
        &mut self,
        filter: AppFilter,
        motion: theme::MotionSpec,
        now: Instant,
    ) {
        self.filter = filter;
        self.rebuild_rows(motion, now);
    }

    pub(super) fn rebuild_rows(&mut self, motion: theme::MotionSpec, now: Instant) {
        let old_ids = self
            .rows
            .iter()
            .map(|&index| self.snapshot[index].id.clone())
            .collect::<Vec<_>>();
        self.rebuild_rows_from_ids(old_ids, motion, now);
    }

    pub(super) fn rebuild_rows_from_ids(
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

    pub(super) fn begin_render_frame(&mut self, motion: theme::MotionSpec, now: Instant) {
        self.last_visible_ids = std::mem::take(&mut self.current_visible_ids);
        self.row_entries.retain(|_, started| {
            !motion.row_fade.is_zero() && now.saturating_duration_since(*started) < motion.row_fade
        });
        self.pending_row_entries.retain(|_, started| {
            !motion.row_fade.is_zero() && now.saturating_duration_since(*started) < motion.row_fade
        });
    }

    pub(super) fn visible_rows_snapshot(&self) -> Vec<(usize, InstalledApp)> {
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

    pub(super) fn row_frame(
        &mut self,
        row: usize,
        motion: theme::MotionSpec,
        now: Instant,
    ) -> RowFrame {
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

    pub(super) fn app_at(&self, row: usize) -> Option<&InstalledApp> {
        self.rows
            .get(row)
            .and_then(|&snapshot_index| self.snapshot.get(snapshot_index))
    }

    pub(super) fn app_id_at(&self, row: usize) -> Option<&str> {
        self.app_at(row).map(|app| app.id.as_str())
    }

    pub(super) fn row_of_id(&self, id: &str) -> Option<usize> {
        self.rows
            .iter()
            .position(|&snapshot_index| self.snapshot[snapshot_index].id == id)
    }

    pub(super) fn sort_indicator(&self, key: AppSortKey) -> ColumnSort {
        if self.sort_explicit && self.sort.key == key {
            match self.sort.direction {
                SortDirection::Ascending => ColumnSort::Ascending,
                SortDirection::Descending => ColumnSort::Descending,
            }
        } else {
            ColumnSort::Default
        }
    }

    pub(super) fn next_sort_direction(&self, key: AppSortKey) -> SortDirection {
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
    pub(super) fn set_sort(&mut self, key: AppSortKey, direction: SortDirection) {
        self.set_sort_with_motion(
            key,
            direction,
            theme::motion_spec(EffectiveMotion::Off),
            Instant::now(),
        );
    }

    pub(super) fn set_sort_with_motion(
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
    pub(super) fn reset_sort(&mut self) {
        self.reset_sort_with_motion(theme::motion_spec(EffectiveMotion::Off), Instant::now());
    }

    pub(super) fn reset_sort_with_motion(&mut self, motion: theme::MotionSpec, now: Instant) {
        self.sort = SortSpec::default();
        self.sort_explicit = false;
        self.rebuild_rows(motion, now);
    }

    pub(super) fn column_width(&self, col: usize) -> Pixels {
        let widths = self.display_column_widths();
        px(f32::from(match col {
            0 => widths.name,
            1 => widths.publisher,
            2 => widths.version,
            3 => widths.size,
            _ => widths.install_date,
        }))
    }

    pub(super) fn cell_text(&self, row: usize, col: usize) -> Option<SharedString> {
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
        KeyBinding::new("ctrl-6", ShowCleanup, Some("UnisInventory")),
        KeyBinding::new("ctrl-7", ShowSettings, Some("UnisInventory")),
    ]);
}
