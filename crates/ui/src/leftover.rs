//! Grouped leftover preview with classification-aware selection.

use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, VirtualListScrollHandle,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    scroll::ScrollableElement as _,
    v_flex, v_virtual_list,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use unis_app::LeftoverPreviewSession;
use unis_core::{
    CleanupDecision, CleanupImpact, InferredAppGroup, LeftoverCounts, LeftoverPreviewItem,
    LeftoverReason, LeftoverReport, LeftoverSelectionSummary, LeftoverSource, LeftoverTarget,
    OwnershipEvidence, RegistryHive, RegistryView, SemanticCategory, classify_semantic_target,
};

use crate::components::{pill, state_icon};
use crate::format::format_size_bytes;
use crate::i18n::{Locale, Strings};
use crate::inventory::InventoryView;
use crate::row_motion::{self, RowFrame};
use crate::scroll_motion::SmoothScroll;
use crate::theme::{self, metrics};

const SECTION_ROW_HEIGHT: f32 = 56.;
const APP_ROW_HEIGHT: f32 = 76.;
const ITEM_ROW_HEIGHT: f32 = 112.;
const COMPACT_SECTION_ROW_HEIGHT: f32 = 48.;
const COMPACT_APP_ROW_HEIGHT: f32 = 50.;
const COMPACT_ITEM_ROW_HEIGHT: f32 = 92.;

#[derive(Clone)]
enum PreviewRow {
    Section {
        decision: CleanupDecision,
        item_count: usize,
        size_bytes: u64,
    },
    App {
        decision: CleanupDecision,
        group: InferredAppGroup,
    },
    Item {
        index: usize,
        last_in_group: bool,
    },
}

impl PreviewRow {
    fn height(&self, embedded: bool) -> Pixels {
        px(match self {
            Self::Section { .. } => {
                if embedded {
                    COMPACT_SECTION_ROW_HEIGHT
                } else {
                    SECTION_ROW_HEIGHT
                }
            }
            Self::App { .. } => {
                if embedded {
                    COMPACT_APP_ROW_HEIGHT
                } else {
                    APP_ROW_HEIGHT
                }
            }
            Self::Item { .. } => {
                if embedded {
                    COMPACT_ITEM_ROW_HEIGHT
                } else {
                    ITEM_ROW_HEIGHT
                }
            }
        })
    }
}

#[derive(Clone)]
enum GhostRow {
    Section {
        decision: CleanupDecision,
        item_count: usize,
        size_bytes: u64,
    },
    App {
        decision: CleanupDecision,
        group: InferredAppGroup,
    },
    Item(LeftoverPreviewItem),
}

struct LeftoverRowExit {
    key: String,
    top: Pixels,
    height: Pixels,
    scroll_offset: Pixels,
    row: GhostRow,
    removed_at: Instant,
}

/// Preview pane for the leftovers of one uninstalled application.
pub struct LeftoverPreviewView {
    session: LeftoverPreviewSession,
    locale: Locale,
    embedded: bool,
    scroll_handle: VirtualListScrollHandle,
    rows: Rc<Vec<PreviewRow>>,
    row_sizes: Rc<Vec<Size<Pixels>>>,
    visible_rows: Range<usize>,
    counts: LeftoverCounts,
    summary: LeftoverSelectionSummary,
    row_entries: std::collections::HashMap<String, Instant>,
    pending_row_entries: std::collections::HashMap<String, Instant>,
    exit_rows: Vec<LeftoverRowExit>,
    cleanup_owner: Option<WeakEntity<InventoryView>>,
}

impl LeftoverPreviewView {
    pub fn new(report: &LeftoverReport, locale: Locale) -> Self {
        Self::from_session(LeftoverPreviewSession::from_report(report), locale)
    }

    pub fn from_session(session: LeftoverPreviewSession, locale: Locale) -> Self {
        let (rows, row_sizes) = preview_rows(session.preview(), false);
        let counts = session.preview().counts();
        let summary = session.summary();
        Self {
            session,
            locale,
            embedded: false,
            scroll_handle: VirtualListScrollHandle::new(),
            rows,
            row_sizes,
            visible_rows: 0..0,
            counts,
            summary,
            row_entries: std::collections::HashMap::new(),
            pending_row_entries: std::collections::HashMap::new(),
            exit_rows: Vec::new(),
            cleanup_owner: None,
        }
    }

    /// Omit the heading when the preview is hosted inside a titled dialog.
    pub fn embedded(mut self) -> Self {
        self.embedded = true;
        let (rows, row_sizes) = preview_rows(self.session.preview(), true);
        self.rows = rows;
        self.row_sizes = row_sizes;
        self
    }

    pub(crate) fn with_cleanup_owner(mut self, owner: WeakEntity<InventoryView>) -> Self {
        self.cleanup_owner = Some(owner);
        self
    }

    pub fn session(&self) -> &LeftoverPreviewSession {
        &self.session
    }

    /// Replace the displayed scan result while keeping the current locale and layout mode.
    pub fn replace_session(&mut self, session: LeftoverPreviewSession, cx: &mut Context<Self>) {
        let motion = theme::motion_spec(theme::effective_motion(cx));
        let now = cx.background_executor().now();
        let old_keys = self
            .rows
            .iter()
            .filter_map(|row| self.row_key(row))
            .collect::<std::collections::HashSet<_>>();
        let mut positions = Vec::with_capacity(self.rows.len());
        let mut y = px(0.);
        for row_size in self.row_sizes.iter() {
            positions.push(y);
            y += row_size.height;
        }
        let exits = if motion.row_fade.is_zero() {
            Vec::new()
        } else {
            let offset = self.scroll_handle.offset().y;
            self.visible_rows
                .clone()
                .filter_map(|row_index| {
                    let row = self.rows.get(row_index)?;
                    let key = self.row_key(row)?;
                    let height = self.row_sizes.get(row_index)?.height;
                    let row = match row {
                        PreviewRow::Section {
                            decision,
                            item_count,
                            size_bytes,
                        } => GhostRow::Section {
                            decision: *decision,
                            item_count: *item_count,
                            size_bytes: *size_bytes,
                        },
                        PreviewRow::App { decision, group } => GhostRow::App {
                            decision: *decision,
                            group: group.clone(),
                        },
                        PreviewRow::Item { index, .. } => {
                            GhostRow::Item(self.session.preview().items.get(*index)?.clone())
                        }
                    };
                    Some((
                        key,
                        positions.get(row_index).copied().unwrap_or(px(0.)) + offset,
                        height,
                        offset,
                        row,
                    ))
                })
                .collect::<Vec<_>>()
        };
        self.session = session;
        let (rows, row_sizes) = preview_rows(self.session.preview(), self.embedded);
        self.rows = rows;
        self.row_sizes = row_sizes;
        let new_keys = self
            .rows
            .iter()
            .filter_map(|row| self.row_key(row))
            .collect::<std::collections::HashSet<_>>();
        self.row_entries.retain(|key, started| {
            new_keys.contains(key) && now.saturating_duration_since(*started) < motion.row_fade
        });
        self.pending_row_entries.retain(|key, started| {
            new_keys.contains(key) && now.saturating_duration_since(*started) < motion.row_fade
        });
        if !motion.row_fade.is_zero() {
            for key in new_keys.difference(&old_keys) {
                if !self.row_entries.contains_key(key) {
                    self.pending_row_entries.entry(key.clone()).or_insert(now);
                }
            }
        }
        self.exit_rows.retain(|exit| {
            !new_keys.contains(&exit.key)
                && now.saturating_duration_since(exit.removed_at) < motion.row_fade
        });
        for (key, top, height, scroll_offset, row) in exits {
            if new_keys.contains(&key) {
                continue;
            }
            self.exit_rows.retain(|exit| exit.key != key);
            self.exit_rows.push(LeftoverRowExit {
                key,
                top,
                height,
                scroll_offset,
                row,
                removed_at: now,
            });
        }
        self.refresh_summary();
        cx.notify();
    }

    fn row_key(&self, row: &PreviewRow) -> Option<String> {
        match row {
            PreviewRow::Section { decision, .. } => {
                Some(format!("section-{}", decision_slug(*decision)))
            }
            PreviewRow::App { decision, group } => {
                Some(format!("app-{}-{}", decision_slug(*decision), group.key))
            }
            PreviewRow::Item { index, .. } => self
                .session
                .preview()
                .items
                .get(*index)
                .map(|item| format!("item-{}", item.key())),
        }
    }

    fn row_frame(&mut self, key: &str, motion: theme::MotionSpec, now: Instant) -> RowFrame {
        let started_at = self.row_entries.get(key).copied().or_else(|| {
            let started = self.pending_row_entries.remove(key)?;
            self.row_entries.insert(key.to_string(), started);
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
            self.row_entries.remove(key);
        }
        frame
    }

    fn refresh_summary(&mut self) {
        self.counts = self.session.preview().counts();
        self.summary = self.session.summary();
    }

    /// Cached selection totals for renderers that show the review header and actions.
    pub fn summary(&self) -> LeftoverSelectionSummary {
        self.summary
    }

    pub fn counts(&self) -> LeftoverCounts {
        self.counts
    }

    #[cfg(test)]
    pub(crate) fn visible_row_range(&self) -> Range<usize> {
        self.visible_rows.clone()
    }

    #[cfg(test)]
    pub(crate) fn first_visible_item(&self) -> Option<usize> {
        self.rows
            .get(self.visible_rows.clone())?
            .iter()
            .find_map(|row| match row {
                PreviewRow::Item { index, .. } => Some(*index),
                PreviewRow::Section { .. } | PreviewRow::App { .. } => None,
            })
    }

    #[cfg(test)]
    pub(crate) fn visible_items(&self) -> Vec<usize> {
        let Some(rows) = self.rows.get(self.visible_rows.clone()) else {
            return Vec::new();
        };
        rows.iter()
            .filter_map(|row| match row {
                PreviewRow::Item { index, .. } => Some(*index),
                PreviewRow::Section { .. } | PreviewRow::App { .. } => None,
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn scroll_top(&self) -> Pixels {
        -self.scroll_handle.offset().y
    }

    pub fn locale(&self) -> Locale {
        self.locale
    }

    pub fn set_locale(&mut self, locale: Locale, cx: &mut Context<Self>) {
        self.locale = locale;
        cx.notify();
    }

    fn toggle_item(&mut self, index: usize, selected: bool, cx: &mut Context<Self>) {
        let Some(item) = self.session.preview().items.get(index) else {
            return;
        };
        if !item.is_selectable() {
            return;
        }
        let key = item.key();
        let _ = self.session.set_selected(&key, selected);
        self.refresh_summary();
        cx.notify();
    }

    fn reset_selection(&mut self, cx: &mut Context<Self>) {
        self.session.reset_selection();
        self.refresh_summary();
        cx.notify();
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.session.clear_selection();
        self.refresh_summary();
        cx.notify();
    }

    fn render_selection_bar(
        &self,
        summary: &LeftoverSelectionSummary,
        counts: LeftoverCounts,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected_text = selected_summary_text(summary, strings);
        h_flex()
            .id("leftover-selection-bar")
            .test_support()
            .flex_none()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(metrics::SPACE_2)
            .child(
                div()
                    .text_size(metrics::FONT_SM)
                    .font_semibold()
                    .child(selected_text),
            )
            .child(self.render_selection_controls(summary, counts, strings, cx))
    }

    fn render_selection_controls(
        &self,
        summary: &LeftoverSelectionSummary,
        counts: LeftoverCounts,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selectable_total = counts.total().saturating_sub(counts.protected);
        h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(metrics::SPACE_2)
            .child(
                Button::new("leftover-reset-selection")
                    .secondary()
                    .xsmall()
                    .label(strings.leftover_reset_selection.clone())
                    .tooltip(strings.leftover_reset_selection_tooltip.clone())
                    .disabled(selectable_total == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reset_selection(cx);
                    })),
            )
            .child(
                Button::new("leftover-clear-selection")
                    .ghost()
                    .xsmall()
                    .label(strings.leftover_clear_selection.clone())
                    .disabled(summary.selected_count == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clear_selection(cx);
                    })),
            )
    }

    fn render_section_header(
        &self,
        decision: CleanupDecision,
        count: usize,
        size_bytes: u64,
        strings: &'static Strings,
        tokens: &theme::Tokens,
    ) -> AnyElement {
        let (label, hint, icon, color) = decision_presentation(decision, strings, tokens);
        let size = (size_bytes > 0).then(|| format_size_bytes(size_bytes));

        let row = v_flex()
            .id(format!("leftover-section-{}", decision_slug(decision)))
            .test_support()
            .w_full()
            .h(if self.embedded {
                px(COMPACT_SECTION_ROW_HEIGHT)
            } else {
                px(SECTION_ROW_HEIGHT)
            })
            .flex_none()
            .overflow_hidden()
            .when(self.embedded, |this| {
                this.border_b_1()
                    .border_color(tokens.border)
                    .bg(tokens.background.opacity(0.45))
            })
            .when(!self.embedded, |this| {
                this.rounded_t(metrics::RADIUS_MD)
                    .border_l_1()
                    .border_r_1()
                    .border_t_1()
                    .border_color(tokens.border)
                    .bg(tokens.surface)
            });
        row.child(
            v_flex()
                .w_full()
                .h_full()
                .justify_center()
                .gap(metrics::SPACE_1)
                .px(metrics::SPACE_3)
                .py(if self.embedded {
                    metrics::SPACE_1
                } else {
                    metrics::SPACE_2
                })
                .when(!self.embedded, |this| this.bg(tokens.muted))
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
                                .text_color(tokens.text)
                                .child(label.to_string()),
                        )
                        .child(pill(
                            count.to_string(),
                            tokens.background,
                            tokens.text_muted,
                        ))
                        .when_some(size, |this, size| {
                            this.child(
                                div()
                                    .text_size(metrics::FONT_XS)
                                    .text_color(tokens.text_muted)
                                    .child(size),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(hint.to_string()),
                ),
        )
        .into_any_element()
    }

    fn render_app_header(
        &self,
        decision: CleanupDecision,
        group: &InferredAppGroup,
        strings: &'static Strings,
        tokens: &theme::Tokens,
    ) -> AnyElement {
        let name = if group.app_name.trim().is_empty() {
            strings.leftover_unidentified_app.clone()
        } else {
            group.app_name.clone()
        };
        let meta = Strings::fill(
            &strings.leftover_app_meta,
            &[
                ("count", &group.item_indices.len().to_string()),
                ("size", &format_size_bytes(group.size_bytes)),
            ],
        );
        let evidence = Strings::fill(
            &strings.leftover_evidence_summary,
            &[("evidence", &evidence_text(&group.evidence, strings))],
        );
        let impact = Strings::fill(
            &strings.leftover_impact_summary,
            &[("impact", &impact_text(&group.possible_impacts, strings))],
        );

        let mut row = v_flex()
            .id(format!(
                "leftover-app-{}-{}",
                decision_slug(decision),
                group.key
            ))
            .test_support()
            .w_full()
            .h(if self.embedded {
                px(COMPACT_APP_ROW_HEIGHT)
            } else {
                px(APP_ROW_HEIGHT)
            })
            .flex_none()
            .overflow_hidden()
            .justify_center()
            .gap(px(2.))
            .px(metrics::SPACE_3)
            .py(if self.embedded {
                metrics::SPACE_1
            } else {
                metrics::SPACE_2
            })
            .when(self.embedded, |this| {
                this.border_b_1()
                    .border_color(tokens.border)
                    .bg(tokens.background.opacity(0.25))
            })
            .when(!self.embedded, |this| {
                this.border_l_1()
                    .border_r_1()
                    .border_t_1()
                    .border_color(tokens.border)
                    .bg(tokens.background.opacity(0.55))
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::Package)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.text_muted),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(metrics::FONT_SM)
                            .font_semibold()
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(metrics::FONT_XS)
                            .text_color(tokens.text_muted)
                            .child(meta),
                    ),
            );
        if self.embedded {
            row = row.child(
                div()
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
                    .child(format!(
                        "{evidence}{}{impact}",
                        strings.cleanup_list_separator
                    )),
            );
        } else {
            row = row
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .truncate()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(evidence),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .truncate()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(impact),
                );
        }
        row.into_any_element()
    }

    fn render_item(
        &self,
        index: usize,
        item: &LeftoverPreviewItem,
        last_in_group: bool,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        mono_font: &SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = item.key();
        let checked = self.session.selection().is_selected(&key);
        let protected = !item.is_selectable();
        let target = target_label(&item.target);
        let source = source_label(item.source, strings);
        let reason = reason_label(item.reason, strings);
        let explanation = Strings::fill(
            &strings.leftover_item_evidence,
            &[
                ("evidence", evidence_label(item.ownership, strings)),
                ("impact", impact_label(item.impact(), strings)),
            ],
        );
        let checkbox_label =
            Strings::fill(&strings.leftover_checkbox_label, &[("target", &target)]);
        let target_color = if protected {
            tokens.text_muted
        } else {
            tokens.text
        };
        let semantic_pill = semantic_badge(&item.target, strings, tokens);
        let size = match item.target {
            LeftoverTarget::FileSystem(_) => item.size_bytes.map(format_size_bytes),
            _ => None,
        };
        let cleanup_owner = self.cleanup_owner.clone();
        let item_key = key.clone();

        h_flex()
            .id(format!("leftover-row-{index}"))
            .test_support()
            .w_full()
            .h(if self.embedded {
                px(COMPACT_ITEM_ROW_HEIGHT)
            } else {
                px(ITEM_ROW_HEIGHT)
            })
            .flex_none()
            .overflow_hidden()
            .items_start()
            .gap(metrics::SPACE_3)
            .px(metrics::SPACE_3)
            .py(if self.embedded {
                metrics::SPACE_1
            } else {
                metrics::SPACE_2
            })
            .border_color(tokens.border)
            .bg(if checked {
                tokens.selection
            } else {
                tokens.surface
            })
            .when(!checked, |this| this.hover(|hover| hover.bg(tokens.hover)))
            .when(self.embedded, |this| this.border_b_1())
            .when(!self.embedded, |this| {
                this.border_l_1()
                    .border_r_1()
                    .border_t_1()
                    .when(last_in_group, |this| {
                        this.border_b_1().rounded_b(metrics::RADIUS_MD)
                    })
            })
            .child(
                Checkbox::new(format!("leftover-item-{index}"))
                    .small()
                    .checked(checked)
                    .disabled(protected)
                    .accessibility_label(checkbox_label)
                    .on_click(cx.listener(move |this, selected, _window, cx| {
                        this.toggle_item(index, *selected, cx);
                    })),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(metrics::FONT_SM)
                            .font_family(mono_font.clone())
                            .line_clamp(2)
                            .text_color(target_color)
                            .child(target),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .flex_wrap()
                            .gap(metrics::SPACE_2)
                            .child(pill(source.to_string(), tokens.muted, tokens.text_muted))
                            .when_some(semantic_pill, |this, badge| this.child(badge))
                            .child(
                                div()
                                    .text_size(metrics::FONT_XS)
                                    .text_color(tokens.text_muted)
                                    .child(reason.to_string()),
                            )
                            .when_some(size, |this, size| {
                                this.child(
                                    div()
                                        .text_size(metrics::FONT_XS)
                                        .text_color(tokens.text_muted)
                                        .child(size),
                                )
                            }),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_size(metrics::FONT_XS)
                            .text_color(tokens.text_muted)
                            .line_clamp(if self.embedded { 1 } else { 2 })
                            .child(explanation),
                    ),
            )
            .when(!protected, |this| {
                this.child(
                    Button::new(format!("leftover-clean-item-{index}"))
                        .warning()
                        .xsmall()
                        .flex_shrink_0()
                        .icon(IconName::Trash)
                        .label(strings.leftover_cleanup_single.clone())
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.session.clear_selection();
                            if this.session.set_selected(&item_key, true).is_ok() {
                                this.refresh_summary();
                            }
                            let view = cx.entity();
                            if let Some(owner) = cleanup_owner.as_ref() {
                                let _ = owner.update_in(cx, move |inventory, window, cx| {
                                    inventory.request_leftover_cleanup_for(view, window, cx);
                                });
                            }
                            cx.notify();
                        })),
                )
            })
            .into_any_element()
    }

    fn render_empty(&self, strings: &'static Strings, tokens: &theme::Tokens) -> impl IntoElement {
        v_flex()
            .id("leftover-empty")
            .test_support()
            .w_full()
            .items_center()
            .justify_center()
            .gap(metrics::SPACE_2)
            .py(metrics::SPACE_6)
            .child(state_icon(
                IconName::CircleCheck,
                tokens.success,
                metrics::ICON_XL,
            ))
            .child(
                div()
                    .text_size(metrics::FONT_LG)
                    .font_semibold()
                    .child(strings.leftover_empty_title.clone()),
            )
            .child(
                div()
                    .text_size(metrics::FONT_MD)
                    .text_color(tokens.text_muted)
                    .child(strings.leftover_empty_body.clone()),
            )
    }

    fn render_ghost_row(
        &self,
        exit: &LeftoverRowExit,
        strings: &'static Strings,
        tokens: &theme::Tokens,
    ) -> AnyElement {
        match &exit.row {
            GhostRow::Section {
                decision,
                item_count,
                size_bytes,
            } => self.render_section_header(*decision, *item_count, *size_bytes, strings, tokens),
            GhostRow::App { decision, group } => {
                self.render_app_header(*decision, group, strings, tokens)
            }
            GhostRow::Item(item) => {
                let target = target_label(&item.target);
                let source = source_label(item.source, strings);
                let reason = reason_label(item.reason, strings);
                let explanation = Strings::fill(
                    &strings.leftover_item_evidence,
                    &[
                        ("evidence", evidence_label(item.ownership, strings)),
                        ("impact", impact_label(item.impact(), strings)),
                    ],
                );
                let semantic_pill = semantic_badge(&item.target, strings, tokens);
                let size = match item.target {
                    LeftoverTarget::FileSystem(_) => item.size_bytes.map(format_size_bytes),
                    _ => None,
                };
                h_flex()
                    .w_full()
                    .h(exit.height)
                    .items_start()
                    .gap(metrics::SPACE_3)
                    .bg(tokens.surface)
                    .px(metrics::SPACE_3)
                    .py(if self.embedded {
                        metrics::SPACE_1
                    } else {
                        metrics::SPACE_2
                    })
                    .when(self.embedded, |this| {
                        this.border_b_1().border_color(tokens.border)
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(metrics::FONT_SM)
                                    .line_clamp(2)
                                    .child(target),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(metrics::SPACE_2)
                                    .child(pill(
                                        source.to_string(),
                                        tokens.muted,
                                        tokens.text_muted,
                                    ))
                                    .when_some(semantic_pill, |this, badge| this.child(badge))
                                    .child(
                                        div()
                                            .text_size(metrics::FONT_XS)
                                            .text_color(tokens.text_muted)
                                            .child(reason.to_string()),
                                    )
                                    .when_some(size, |this, size| {
                                        this.child(
                                            div()
                                                .text_size(metrics::FONT_XS)
                                                .text_color(tokens.text_muted)
                                                .child(size),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .text_size(metrics::FONT_XS)
                                    .text_color(tokens.text_muted)
                                    .line_clamp(if self.embedded { 1 } else { 2 })
                                    .child(explanation),
                            ),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let strings = self.locale.strings();
        let tokens = theme::tokens(cx);
        let motion = theme::motion_spec(theme::effective_motion(cx));
        let now = cx.background_executor().now();
        let view_id = cx.entity().entity_id();
        self.row_entries.retain(|_, started| {
            !motion.row_fade.is_zero() && now.saturating_duration_since(*started) < motion.row_fade
        });
        self.pending_row_entries.retain(|_, started| {
            !motion.row_fade.is_zero() && now.saturating_duration_since(*started) < motion.row_fade
        });
        let smooth_scroll = matches!(
            theme::effective_motion(cx),
            unis_core::EffectiveMotion::Full
        );
        let mono_font = cx.theme().mono_font_family.clone();
        let preview = self.session.preview();
        let counts = self.counts;
        let summary = self.summary;
        let empty = preview.is_empty();
        let preview_entity = cx.entity();
        let heading = Strings::fill(&strings.leftover_heading, &[("app", &preview.app_name)]);
        let summary_text = Strings::fill(
            &strings.leftover_summary,
            &[
                ("recommended", &counts.safe_to_clean.to_string()),
                ("needs_decision", &counts.needs_review.to_string()),
                ("untouched", &counts.protected.to_string()),
            ],
        );
        self.exit_rows
            .retain(|exit| now.saturating_duration_since(exit.removed_at) < motion.row_fade);
        let mut exit_elements = Vec::new();
        let mut exits_animating = false;
        let current_scroll = self.scroll_handle.offset().y;
        for exit in &self.exit_rows {
            let frame = row_motion::leave(motion, exit.removed_at, now);
            if !frame.active {
                continue;
            }
            exits_animating = true;
            let top = exit.top + (current_scroll - exit.scroll_offset);
            exit_elements.push(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(top)
                    .h(exit.height)
                    .opacity(frame.opacity)
                    .child(self.render_ghost_row(exit, strings, &tokens))
                    .into_any_element(),
            );
        }
        if exits_animating {
            theme::request_render_frame(window, view_id);
        }
        let snapshot_summary = self.session.diff().map(|diff| {
            Strings::fill(
                &strings.leftover_snapshot_compared,
                &[
                    ("removed", &diff.removed_count().to_string()),
                    ("added", &diff.added_count().to_string()),
                    ("changed", &diff.changed_count().to_string()),
                ],
            )
        });
        let selected_text = selected_summary_text(&summary, strings);
        let (header, selection_bar) = if self.embedded {
            let detail = if empty {
                summary_text.clone()
            } else if let Some(snapshot) = snapshot_summary.as_ref() {
                format!("{summary_text}{}{snapshot}", strings.cleanup_list_separator)
            } else {
                summary_text.clone()
            };
            let detail_span = div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(metrics::FONT_XS)
                .text_color(tokens.text_muted)
                .child(detail);
            let detail_span = if snapshot_summary.is_some() {
                detail_span
                    .id("leftover-snapshot-summary")
                    .test_support()
                    .into_any_element()
            } else {
                detail_span.into_any_element()
            };
            let band = h_flex()
                .id("leftover-selection-bar")
                .test_support()
                .flex_none()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap(metrics::SPACE_3)
                .px(metrics::SPACE_3)
                .py(metrics::SPACE_1)
                .bg(tokens.muted)
                .border_b_1()
                .border_color(tokens.border)
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(metrics::SPACE_2)
                        .when(!empty, |this| {
                            this.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(metrics::FONT_SM)
                                    .font_semibold()
                                    .text_color(tokens.text)
                                    .child(selected_text),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(metrics::FONT_SM)
                                    .text_color(tokens.text_muted)
                                    .child("·"),
                            )
                        })
                        .child(detail_span),
                )
                .when(!empty, |this| {
                    this.child(self.render_selection_controls(&summary, counts, strings, cx))
                });
            (band.into_any_element(), None)
        } else {
            let mut header = v_flex()
                .flex_none()
                .gap(metrics::SPACE_1)
                .child(
                    div()
                        .text_size(metrics::FONT_XL)
                        .font_semibold()
                        .child(heading),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_SM)
                        .text_color(tokens.text_muted)
                        .child(summary_text),
                );
            if let Some(text) = snapshot_summary {
                header = header.child(
                    div()
                        .id("leftover-snapshot-summary")
                        .test_support()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(text),
                );
            }
            (
                header.into_any_element(),
                Some(
                    self.render_selection_bar(&summary, counts, strings, cx)
                        .into_any_element(),
                ),
            )
        };

        let rows = self.rows.clone();
        let row_sizes = self.row_sizes.clone();
        let scroll_handle = self.scroll_handle.base_handle().clone();
        let list = (!empty || !exit_elements.is_empty()).then(|| {
            let mut frame = div()
                .id("leftover-preview-list-frame")
                .test_support()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full();
            if !empty {
                frame = frame
                    .child(SmoothScroll::new(
                        "leftover-smooth-scroll",
                        scroll_handle,
                        v_virtual_list(
                            preview_entity,
                            "leftover-preview-list",
                            row_sizes,
                            move |this, range, window, cx| {
                                this.visible_rows = range.clone();
                                let mut animating = false;
                                let elements = range
                                    .filter_map(|row_index| {
                                        let row = rows.get(row_index)?.clone();
                                        let key = this.row_key(&row)?;
                                        let height = row.height(this.embedded);
                                        let frame = this.row_frame(&key, motion, now);
                                        if frame.active {
                                            animating = true;
                                        }
                                        let element = match row {
                                            PreviewRow::Section {
                                                decision,
                                                item_count,
                                                size_bytes,
                                            } => this.render_section_header(
                                                decision, item_count, size_bytes, strings, &tokens,
                                            ),
                                            PreviewRow::App { decision, group } => this
                                                .render_app_header(
                                                    decision, &group, strings, &tokens,
                                                ),
                                            PreviewRow::Item {
                                                index,
                                                last_in_group,
                                            } => {
                                                let item =
                                                    this.session.preview().items.get(index)?;
                                                this.render_item(
                                                    index,
                                                    item,
                                                    last_in_group,
                                                    strings,
                                                    &tokens,
                                                    &mono_font,
                                                    cx,
                                                )
                                            }
                                        };
                                        Some(if frame.active {
                                            div()
                                                .w_full()
                                                .h(height)
                                                .flex_none()
                                                .opacity(frame.opacity)
                                                .when(frame.offset != px(0.), |this| {
                                                    this.relative().top(frame.offset)
                                                })
                                                .child(element)
                                                .into_any_element()
                                        } else {
                                            element
                                        })
                                    })
                                    .collect::<Vec<AnyElement>>();
                                if animating {
                                    theme::request_render_frame(window, view_id);
                                }
                                elements
                            },
                        )
                        .track_scroll(&self.scroll_handle)
                        .size_full(),
                        smooth_scroll,
                    ))
                    .vertical_scrollbar(&self.scroll_handle);
            }
            if !exit_elements.is_empty() {
                frame = frame.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .overflow_hidden()
                        .children(exit_elements),
                );
            }
            frame
        });

        let mut panel = v_flex()
            .id("leftover-preview")
            .test_support()
            .w_full()
            .flex_1()
            .min_h_0()
            .max_h_full();
        panel = if self.embedded {
            panel.gap_0().child(header)
        } else {
            panel
                .gap(metrics::SPACE_3)
                .child(header)
                .when_some(selection_bar.filter(|_| !empty), |this, bar| {
                    this.child(bar)
                })
        };
        panel
            .when(empty, |this| {
                this.child(self.render_empty(strings, &tokens))
            })
            .when_some(list, |this, list| this.child(list))
    }
}

impl Render for LeftoverPreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_panel(window, cx)
    }
}

fn selected_summary_text(summary: &LeftoverSelectionSummary, strings: &'static Strings) -> String {
    if summary.selected_count == 0 {
        strings.leftover_no_selection.clone()
    } else {
        Strings::fill(
            &strings.leftover_selected_summary,
            &[
                ("count", &summary.selected_count.to_string()),
                ("size", &format_size_bytes(summary.selected_bytes)),
            ],
        )
    }
}

fn decision_slug(decision: CleanupDecision) -> &'static str {
    match decision {
        CleanupDecision::Recommended => "recommended",
        CleanupDecision::NeedsDecision => "needs-decision",
        CleanupDecision::Untouched => "untouched",
    }
}

fn preview_rows(
    preview: &unis_core::LeftoverPreview,
    embedded: bool,
) -> (Rc<Vec<PreviewRow>>, Rc<Vec<Size<Pixels>>>) {
    let mut rows = Vec::new();
    for section in preview.decision_groups().sections {
        rows.push(PreviewRow::Section {
            decision: section.decision,
            item_count: section.item_count,
            size_bytes: section.size_bytes,
        });
        for group in section.apps {
            let last_position = group.item_indices.len().saturating_sub(1);
            let item_indices = group.item_indices.clone();
            rows.push(PreviewRow::App {
                decision: section.decision,
                group,
            });
            rows.extend(
                item_indices
                    .into_iter()
                    .enumerate()
                    .map(|(position, index)| PreviewRow::Item {
                        index,
                        last_in_group: position == last_position,
                    }),
            );
        }
    }
    let sizes = rows
        .iter()
        .map(|row| size(px(1.), row.height(embedded)))
        .collect();
    (Rc::new(rows), Rc::new(sizes))
}

fn decision_presentation(
    decision: CleanupDecision,
    strings: &'static Strings,
    tokens: &theme::Tokens,
) -> (&'static str, &'static str, IconName, Hsla) {
    match decision {
        CleanupDecision::Recommended => (
            strings.leftover_section_recommended.as_str(),
            strings.leftover_section_recommended_hint.as_str(),
            IconName::CircleCheck,
            tokens.success,
        ),
        CleanupDecision::NeedsDecision => (
            strings.leftover_section_needs_decision.as_str(),
            strings.leftover_section_needs_decision_hint.as_str(),
            IconName::TriangleAlert,
            tokens.warning,
        ),
        CleanupDecision::Untouched => (
            strings.leftover_section_untouched.as_str(),
            strings.leftover_section_untouched_hint.as_str(),
            IconName::Ban,
            tokens.danger,
        ),
    }
}

pub(crate) fn evidence_label(
    evidence: OwnershipEvidence,
    strings: &'static Strings,
) -> &'static str {
    match evidence {
        OwnershipEvidence::Unknown => strings.leftover_evidence_unknown.as_str(),
        OwnershipEvidence::NameMatch => strings.leftover_evidence_name_match.as_str(),
        OwnershipEvidence::RegisteredInstallLocation => strings
            .leftover_evidence_registered_install_location
            .as_str(),
        OwnershipEvidence::RegisteredUninstallEntry => strings
            .leftover_evidence_registered_uninstall_entry
            .as_str(),
        OwnershipEvidence::VerifiedAssociation => {
            strings.leftover_evidence_verified_association.as_str()
        }
        OwnershipEvidence::UserConfirmed => strings.leftover_evidence_user_confirmed.as_str(),
    }
}

fn evidence_text(evidence: &[OwnershipEvidence], strings: &'static Strings) -> String {
    evidence
        .iter()
        .map(|evidence| evidence_label(*evidence, strings))
        .collect::<Vec<_>>()
        .join(&strings.list_separator)
}

fn impact_label(impact: CleanupImpact, strings: &'static Strings) -> &'static str {
    match impact {
        CleanupImpact::InstallFiles => strings.leftover_impact_install_files.as_str(),
        CleanupImpact::ApplicationData => strings.leftover_impact_application_data.as_str(),
        CleanupImpact::Shortcut => strings.leftover_impact_shortcut.as_str(),
        CleanupImpact::UninstallRegistration => {
            strings.leftover_impact_uninstall_registration.as_str()
        }
        CleanupImpact::SoftwareSettings => strings.leftover_impact_software_settings.as_str(),
        CleanupImpact::FileAssociation => strings.leftover_impact_file_association.as_str(),
        CleanupImpact::ComRegistration => strings.leftover_impact_com_registration.as_str(),
        CleanupImpact::Service => strings.leftover_impact_service.as_str(),
        CleanupImpact::StartupEntry => strings.leftover_impact_startup_entry.as_str(),
        CleanupImpact::ScheduledTask => strings.leftover_impact_scheduled_task.as_str(),
        CleanupImpact::Protected => strings.leftover_impact_protected.as_str(),
    }
}

fn impact_text(impacts: &[CleanupImpact], strings: &'static Strings) -> String {
    impacts
        .iter()
        .map(|impact| impact_label(*impact, strings))
        .collect::<Vec<_>>()
        .join(&strings.list_separator)
}

fn hive_label(hive: RegistryHive) -> &'static str {
    match hive {
        RegistryHive::LocalMachine => "HKLM",
        RegistryHive::CurrentUser => "HKCU",
    }
}

fn view_label(view: RegistryView) -> &'static str {
    match view {
        RegistryView::Registry64 => "64-bit",
        RegistryView::Registry32 => "32-bit",
    }
}

fn registry_key_label(key: &unis_core::RegistryKeyRef) -> String {
    format!(
        "{} ({}) \\ {}",
        hive_label(key.hive),
        view_label(key.view),
        key.path
    )
}

fn semantic_badge(
    target: &LeftoverTarget,
    strings: &Strings,
    tokens: &theme::Tokens,
) -> Option<AnyElement> {
    match classify_semantic_target(target) {
        SemanticCategory::UserDataOrSaves => Some(
            pill(
                strings.semantic_user_data.clone(),
                tokens.warning_subtle,
                tokens.warning,
            )
            .into_any_element(),
        ),
        SemanticCategory::Config => Some(
            pill(
                strings.semantic_config.clone(),
                tokens.muted,
                tokens.text_muted,
            )
            .into_any_element(),
        ),
        SemanticCategory::CacheOrTemp => Some(
            pill(
                strings.semantic_cache.clone(),
                tokens.accent_subtle,
                tokens.accent_text,
            )
            .into_any_element(),
        ),
        SemanticCategory::LogsOrDumps => Some(
            pill(
                strings.semantic_logs.clone(),
                tokens.muted,
                tokens.text_muted,
            )
            .into_any_element(),
        ),
        SemanticCategory::ProgramBinary
        | SemanticCategory::SystemIntegration
        | SemanticCategory::Other => None,
    }
}

pub(crate) fn target_label(target: &LeftoverTarget) -> String {
    match target {
        LeftoverTarget::FileSystem(path) => path.display().to_string(),
        LeftoverTarget::RegistryKey(key) => registry_key_label(key),
        LeftoverTarget::RegistryValue { key, name } => {
            format!("{} \\ {}", registry_key_label(key), name)
        }
    }
}

pub(crate) fn source_label(source: LeftoverSource, strings: &'static Strings) -> &'static str {
    match source {
        LeftoverSource::InstallLocation => strings.leftover_source_install_location.as_str(),
        LeftoverSource::ApplicationData => strings.leftover_source_application_data.as_str(),
        LeftoverSource::Shortcut => strings.leftover_source_shortcut.as_str(),
        LeftoverSource::UninstallRegistryKey => {
            strings.leftover_source_uninstall_registry_key.as_str()
        }
        LeftoverSource::SoftwareRegistryKey => {
            strings.leftover_source_software_registry_key.as_str()
        }
        LeftoverSource::FileAssociation => strings.leftover_source_file_association.as_str(),
        LeftoverSource::ComRegistryKey => strings.leftover_source_com_registry_key.as_str(),
        LeftoverSource::Service => strings.leftover_source_service.as_str(),
        LeftoverSource::StartupEntry => strings.leftover_source_startup_entry.as_str(),
        LeftoverSource::ScheduledTask => strings.leftover_source_scheduled_task.as_str(),
    }
}

pub(crate) fn reason_label(reason: LeftoverReason, strings: &'static Strings) -> &'static str {
    match reason {
        LeftoverReason::RegisteredInstallLocation => {
            strings.leftover_reason_registered_install_location.as_str()
        }
        LeftoverReason::OwnedApplicationData => {
            strings.leftover_reason_owned_application_data.as_str()
        }
        LeftoverReason::VerifiedShortcut => strings.leftover_reason_verified_shortcut.as_str(),
        LeftoverReason::RegisteredUninstallKey => {
            strings.leftover_reason_registered_uninstall_key.as_str()
        }
        LeftoverReason::OwnedSoftwareKey => strings.leftover_reason_owned_software_key.as_str(),
        LeftoverReason::VerifiedFileAssociation => {
            strings.leftover_reason_verified_file_association.as_str()
        }
        LeftoverReason::VerifiedComRegistration => {
            strings.leftover_reason_verified_com_registration.as_str()
        }
        LeftoverReason::OwnedService => strings.leftover_reason_owned_service.as_str(),
        LeftoverReason::OwnedStartupEntry => strings.leftover_reason_owned_startup_entry.as_str(),
        LeftoverReason::OwnedScheduledTask => strings.leftover_reason_owned_scheduled_task.as_str(),
        LeftoverReason::UserConfirmed => strings.leftover_reason_user_confirmed.as_str(),
        LeftoverReason::NameMatchRequiresReview => {
            strings.leftover_reason_name_match_requires_review.as_str()
        }
        LeftoverReason::OwnershipUnknown => strings.leftover_reason_ownership_unknown.as_str(),
        LeftoverReason::PathNotObserved => strings.leftover_reason_path_not_observed.as_str(),
        LeftoverReason::OutsideAllowedRoots => {
            strings.leftover_reason_outside_allowed_roots.as_str()
        }
        LeftoverReason::SourceTargetMismatch => {
            strings.leftover_reason_source_target_mismatch.as_str()
        }
        LeftoverReason::NotAShortcut => strings.leftover_reason_not_a_shortcut.as_str(),
        LeftoverReason::ProtectedRoot => strings.leftover_reason_protected_root.as_str(),
        LeftoverReason::ProtectedSystemDirectory => {
            strings.leftover_reason_protected_system_directory.as_str()
        }
        LeftoverReason::ProtectedUserDirectory => {
            strings.leftover_reason_protected_user_directory.as_str()
        }
        LeftoverReason::ProtectedApplicationData => {
            strings.leftover_reason_protected_application_data.as_str()
        }
        LeftoverReason::ReparsePoint => strings.leftover_reason_reparse_point.as_str(),
        LeftoverReason::NestedReparsePoint => strings.leftover_reason_nested_reparse_point.as_str(),
        LeftoverReason::InvalidPath => strings.leftover_reason_invalid_path.as_str(),
        LeftoverReason::InvalidRegistryPath => {
            strings.leftover_reason_invalid_registry_path.as_str()
        }
        LeftoverReason::ProtectedRegistryRoot => {
            strings.leftover_reason_protected_registry_root.as_str()
        }
        LeftoverReason::RegistryScopeNotAllowed => {
            strings.leftover_reason_registry_scope_not_allowed.as_str()
        }
        LeftoverReason::InvalidStartupValueName => {
            strings.leftover_reason_invalid_startup_value_name.as_str()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Entity, TestAppContext, VisualTestContext, px, size};
    use unis_core::{
        LeftoverCandidate, LeftoverClass, OwnershipEvidence, PathFacts, RegistryKeyRef,
        SnapshotDiff,
    };

    use super::{
        LeftoverPreviewItem, LeftoverPreviewView, LeftoverReason, LeftoverReport,
        LeftoverSelectionSummary, LeftoverSource, LeftoverTarget, Locale, RegistryHive,
        RegistryView, reason_label, selected_summary_text, source_label, target_label,
    };

    fn all_sources() -> [LeftoverSource; 10] {
        [
            LeftoverSource::InstallLocation,
            LeftoverSource::ApplicationData,
            LeftoverSource::Shortcut,
            LeftoverSource::UninstallRegistryKey,
            LeftoverSource::SoftwareRegistryKey,
            LeftoverSource::FileAssociation,
            LeftoverSource::ComRegistryKey,
            LeftoverSource::Service,
            LeftoverSource::StartupEntry,
            LeftoverSource::ScheduledTask,
        ]
    }

    fn all_reasons() -> [LeftoverReason; 28] {
        [
            LeftoverReason::RegisteredInstallLocation,
            LeftoverReason::OwnedApplicationData,
            LeftoverReason::VerifiedShortcut,
            LeftoverReason::RegisteredUninstallKey,
            LeftoverReason::OwnedSoftwareKey,
            LeftoverReason::VerifiedFileAssociation,
            LeftoverReason::VerifiedComRegistration,
            LeftoverReason::OwnedService,
            LeftoverReason::OwnedStartupEntry,
            LeftoverReason::OwnedScheduledTask,
            LeftoverReason::UserConfirmed,
            LeftoverReason::NameMatchRequiresReview,
            LeftoverReason::OwnershipUnknown,
            LeftoverReason::PathNotObserved,
            LeftoverReason::OutsideAllowedRoots,
            LeftoverReason::SourceTargetMismatch,
            LeftoverReason::NotAShortcut,
            LeftoverReason::ProtectedRoot,
            LeftoverReason::ProtectedSystemDirectory,
            LeftoverReason::ProtectedUserDirectory,
            LeftoverReason::ProtectedApplicationData,
            LeftoverReason::ReparsePoint,
            LeftoverReason::NestedReparsePoint,
            LeftoverReason::InvalidPath,
            LeftoverReason::InvalidRegistryPath,
            LeftoverReason::ProtectedRegistryRoot,
            LeftoverReason::RegistryScopeNotAllowed,
            LeftoverReason::InvalidStartupValueName,
        ]
    }

    #[test]
    fn labels_cover_every_source_and_reason_in_both_locales() {
        for locale in Locale::ALL {
            let strings = locale.strings();
            for source in all_sources() {
                assert!(!source_label(source, strings).trim().is_empty());
            }
            for reason in all_reasons() {
                assert!(!reason_label(reason, strings).trim().is_empty());
            }
            assert!(!source_label(LeftoverSource::ScheduledTask, strings).is_empty());
            assert!(!reason_label(LeftoverReason::ProtectedSystemDirectory, strings).is_empty());
        }
        assert_eq!(
            reason_label(
                LeftoverReason::RegisteredInstallLocation,
                Locale::ZhCn.strings()
            ),
            "注册表记录的安装目录"
        );
        assert_eq!(
            reason_label(
                LeftoverReason::RegisteredInstallLocation,
                Locale::En.strings()
            ),
            "Install folder from the uninstall entry"
        );
    }

    #[test]
    fn formats_filesystem_and_registry_targets() {
        assert_eq!(
            target_label(&LeftoverTarget::FileSystem(PathBuf::from(
                r"C:\Program Files\Contoso"
            ))),
            r"C:\Program Files\Contoso"
        );
        let key = RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Contoso",
        );
        assert_eq!(
            target_label(&LeftoverTarget::RegistryKey(key.clone())),
            r"HKCU (64-bit) \ Software\Contoso"
        );
        assert_eq!(
            target_label(&LeftoverTarget::RegistryValue {
                key,
                name: "ContosoAgent".to_string(),
            }),
            r"HKCU (64-bit) \ Software\Contoso \ ContosoAgent"
        );
    }

    fn report() -> LeftoverReport {
        fn classified(
            target: LeftoverTarget,
            source: LeftoverSource,
            ownership: OwnershipEvidence,
            classification: LeftoverClass,
            reason: LeftoverReason,
            size: Option<u64>,
        ) -> unis_core::ClassifiedLeftover {
            unis_core::ClassifiedLeftover {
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
            app_id: "registry:hkcu:64:Contoso".to_string(),
            app_name: "Contoso Editor".to_string(),
            items: vec![
                classified(
                    LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso")),
                    LeftoverSource::InstallLocation,
                    OwnershipEvidence::RegisteredInstallLocation,
                    LeftoverClass::SafeToClean,
                    LeftoverReason::RegisteredInstallLocation,
                    Some(2 * 1024 * 1024),
                ),
                classified(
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
                classified(
                    LeftoverTarget::FileSystem(PathBuf::from(
                        r"C:\Users\Contoso\AppData\Local\Contoso",
                    )),
                    LeftoverSource::ApplicationData,
                    OwnershipEvidence::NameMatch,
                    LeftoverClass::NeedsReview,
                    LeftoverReason::NameMatchRequiresReview,
                    Some(4096),
                ),
                classified(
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

    fn open_preview(
        cx: &mut TestAppContext,
        report: LeftoverReport,
        locale: Locale,
    ) -> (Entity<LeftoverPreviewView>, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        cx.add_window_view(move |_window, _cx| LeftoverPreviewView::new(&report, locale))
    }

    fn report_with_item_names(names: &[String]) -> LeftoverReport {
        LeftoverReport {
            app_id: "registry:hkcu:64:Contoso".to_string(),
            app_name: "Contoso Editor".to_string(),
            items: names
                .iter()
                .map(|name| unis_core::ClassifiedLeftover {
                    candidate: LeftoverCandidate {
                        target: LeftoverTarget::FileSystem(PathBuf::from(format!(
                            r"C:\Program Files\Contoso\{name}"
                        ))),
                        source: LeftoverSource::InstallLocation,
                        ownership: OwnershipEvidence::RegisteredInstallLocation,
                        path_facts: Some(PathFacts::default()),
                    },
                    classification: LeftoverClass::SafeToClean,
                    reason: LeftoverReason::RegisteredInstallLocation,
                    observed_size_bytes: Some(1024),
                })
                .collect(),
            diff: None,
        }
    }

    fn set_test_motion(cx: &mut VisualTestContext, motion: unis_core::EffectiveMotion) {
        let resolved = unis_core::ResolvedAppearance {
            motion,
            ..Default::default()
        };
        cx.update(|window, cx| crate::theme::apply_appearance(&resolved, Some(window), cx));
    }

    #[gpui_kit::test]
    fn groups_items_and_guards_selection_by_classification(cx: &mut TestAppContext) {
        let (view, cx) = open_preview(cx, report(), Locale::ZhCn);
        let handle = cx.windows()[0];
        cx.simulate_window_resize(handle, size(px(900.), px(1180.)));
        cx.update(|window, cx| window.render_frame(cx));

        view.read_with(cx, |view, _| {
            let summary = view.session().summary();
            assert_eq!(summary.selected_count, 2);
            assert_eq!(summary.selected_safe, 2);
            assert_eq!(summary.selected_review, 0);
            assert_eq!(summary.total_safe, 2);
            assert_eq!(summary.total_review, 1);
            assert_eq!(summary.total_protected, 1);
            assert_eq!(summary.selected_bytes, 2 * 1024 * 1024);
        });
        cx.update(|window, _| {
            assert!(window.try_find("leftover-preview").is_some());
            assert!(window.try_find("leftover-section-recommended").is_some());
            assert!(window.try_find("leftover-section-needs-decision").is_some());
            assert!(window.try_find("leftover-section-untouched").is_some());
            assert!(
                window
                    .try_find("leftover-app-recommended-contosoeditor")
                    .is_some()
            );
            assert!(
                window
                    .try_find("leftover-app-needs-decision-contosoeditor")
                    .is_some()
            );
            assert!(window.try_find("leftover-item-0").is_some());
            assert!(window.try_find("leftover-item-2").is_some());
            assert!(window.try_find("leftover-item-3").is_some());
            assert!(window.try_find("leftover-snapshot-summary").is_none());
        });

        cx.update(|window, cx| {
            window.click("leftover-item-2", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            let summary = view.session().summary();
            assert_eq!(summary.selected_count, 3);
            assert_eq!(summary.selected_review, 1);
            assert_eq!(summary.selected_bytes, 2 * 1024 * 1024 + 4096);
        });

        cx.update(|window, cx| {
            window.click("leftover-item-3", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            let summary = view.session().summary();
            assert_eq!(summary.selected_count, 3);
            assert_eq!(summary.selected_review, 1);
            let protected_key = view
                .session()
                .preview()
                .items
                .iter()
                .find(|item| item.classification == LeftoverClass::Protected)
                .map(LeftoverPreviewItem::key)
                .expect("protected item");
            assert!(!view.session().selection().is_selected(&protected_key));
        });

        cx.update(|window, cx| {
            window.click("leftover-clear-selection", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            let summary = view.session().summary();
            assert_eq!(summary.selected_count, 0);
            assert_eq!(summary.selected_bytes, 0);
        });
        cx.update(|window, cx| {
            window.click("leftover-reset-selection", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            let summary = view.session().summary();
            assert_eq!(summary.selected_count, 2);
            assert_eq!(summary.selected_review, 0);
            assert_eq!(summary.selected_bytes, 2 * 1024 * 1024);
        });
    }

    #[gpui_kit::test]
    fn shows_snapshot_comparison_summary_when_diff_is_present(cx: &mut TestAppContext) {
        let mut with_diff = report();
        with_diff.diff = Some(SnapshotDiff::default());
        let (view, cx) = open_preview(cx, with_diff, Locale::En);
        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, _| {
            assert!(window.try_find("leftover-snapshot-summary").is_some());
        });
        view.read_with(cx, |view, _| {
            assert!(view.session().diff().is_some());
        });
    }

    #[gpui_kit::test]
    fn shows_empty_state_and_localizes_in_dark_theme(cx: &mut TestAppContext) {
        let empty = LeftoverReport {
            app_id: "registry:hkcu:64:Contoso".to_string(),
            app_name: "Contoso Editor".to_string(),
            items: Vec::new(),
            diff: None,
        };
        let (view, cx) = open_preview(cx, empty, Locale::En);
        cx.update(|_, cx| Theme::change(ThemeMode::Dark, None, cx));
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert_eq!(view.locale(), Locale::En);
            assert!(view.session().preview().is_empty());
        });
        cx.update(|window, cx| {
            assert!(window.try_find("leftover-empty").is_some());
            assert!(window.try_find("leftover-section-recommended").is_none());
            assert!(cx.theme().is_dark());
        });
    }

    #[gpui_kit::test]
    fn keeps_preview_controls_inside_the_window_at_supported_scales(cx: &mut TestAppContext) {
        let (view, cx) = open_preview(cx, report(), Locale::En);
        cx.update(|window, cx| window.render_frame(cx));
        let handle = cx.windows()[0];
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                let root = window.find("leftover-preview").bounds();
                let reset = window.find("leftover-reset-selection").bounds();
                let clear = window.find("leftover-clear-selection").bounds();
                assert!(root.size.width > px(100.), "root width at {scale}");
                assert!(
                    root.origin.x + root.size.width <= px(901.),
                    "root overflow at {scale}"
                );
                assert!(reset.size.width > px(0.), "reset visible at {scale}");
                assert!(clear.size.width > px(0.), "clear visible at {scale}");
            });
        }
        view.read_with(cx, |view, _| {
            assert_eq!(view.session().summary().selected_count, 2);
        });
    }

    #[gpui_kit::test]
    fn row_motion_animates_only_built_leftover_rows_and_honors_levels(cx: &mut TestAppContext) {
        use unis_core::EffectiveMotion;

        let old_names: Vec<String> = (0..120).map(|i| format!("old-{i:03}")).collect();
        let new_names: Vec<String> = (0..120).map(|i| format!("new-{i:03}")).collect();
        let (view, cx) = open_preview(cx, report_with_item_names(&old_names), Locale::En);
        let handle = cx.windows()[0];
        cx.simulate_window_resize(handle, size(px(900.), px(760.)));
        set_test_motion(cx, EffectiveMotion::Full);
        cx.update(|window, cx| window.render_frame(cx));
        assert!(
            view.read_with(cx, |view, _| view.visible_rows.len()) > 0,
            "the virtual list reports built rows"
        );

        let session =
            unis_app::LeftoverPreviewSession::from_report(&report_with_item_names(&new_names));
        view.update(cx, |view, cx| view.replace_session(session, cx));
        cx.update(|window, cx| window.render_frame(cx));
        let (removed_at, new_key) = view.read_with(cx, |view, _| {
            let exit = view
                .exit_rows
                .first()
                .expect("removed visible rows leave a ghost");
            assert!(
                matches!(&exit.row, super::GhostRow::Item(item) if item.key().contains("old-")),
                "the exit layer keeps the exact removed row"
            );
            let key = view
                .row_entries
                .keys()
                .find(|key| key.contains("new-"))
                .cloned()
                .expect("a visible new row started entering");
            (exit.removed_at, key)
        });
        let after = view.read_with(cx, |view, _| {
            (
                view.row_entries.len(),
                view.pending_row_entries.len(),
                view.exit_rows.len(),
            )
        });
        assert!(
            after.0 > 0 && after.0 < new_names.len(),
            "only built new rows start entering: {after:?}"
        );
        assert!(
            after.1 > 0,
            "unbuilt new rows stay pending until they render: {after:?}"
        );
        assert!(after.2 > 0, "visible removed rows fade out: {after:?}");
        let full = crate::theme::motion_spec(EffectiveMotion::Full);
        let full_frame = view.update(cx, |view, _| view.row_frame(&new_key, full, removed_at));
        assert!(full_frame.active);
        assert_eq!(full_frame.offset, full.row_offset);
        assert!(full_frame.opacity < 0.1);
        cx.update(|window, _| {
            assert_eq!(
                window.find_all("leftover-item-0").len(),
                1,
                "the exit layer adds no interactive row and no duplicate hitbox"
            );
        });

        cx.executor().advance_clock(Duration::from_millis(200));
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(view.exit_rows.is_empty(), "finished ghosts are dropped");
            assert!(
                view.row_entries.is_empty(),
                "finished entries stop animating"
            );
            assert!(view.pending_row_entries.is_empty());
        });
        cx.update(|window, cx| {
            assert_eq!(window.simulate_next_frame(cx), 0);
        });

        set_test_motion(cx, EffectiveMotion::Reduced);
        let reduced_names: Vec<String> = (0..4).map(|i| format!("reduced-{i:03}")).collect();
        let session =
            unis_app::LeftoverPreviewSession::from_report(&report_with_item_names(&reduced_names));
        view.update(cx, |view, cx| view.replace_session(session, cx));
        cx.update(|window, cx| window.render_frame(cx));
        let (reduced_at, reduced_key, reduced_exits) = view.read_with(cx, |view, _| {
            let key = view
                .row_entries
                .keys()
                .find(|key| key.contains("reduced-"))
                .cloned()
                .expect("reduced motion still starts a fade for built rows");
            let exit = view
                .exit_rows
                .first()
                .expect("reduced motion still fades removed rows");
            (exit.removed_at, key, view.exit_rows.len())
        });
        assert!(reduced_exits > 0);
        let reduced = crate::theme::motion_spec(EffectiveMotion::Reduced);
        let reduced_frame = view.update(cx, |view, _| {
            view.row_frame(&reduced_key, reduced, reduced_at)
        });
        assert!(reduced_frame.active, "reduced motion keeps a short fade");
        assert_eq!(
            reduced_frame.offset,
            px(0.),
            "reduced motion never shifts rows"
        );
        cx.executor().advance_clock(Duration::from_millis(130));
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
            assert_eq!(window.simulate_next_frame(cx), 0);
        });
        view.read_with(cx, |view, _| {
            assert!(view.exit_rows.is_empty());
            assert!(view.row_entries.is_empty());
        });

        set_test_motion(cx, EffectiveMotion::Off);
        let off_names: Vec<String> = (0..4).map(|i| format!("off-{i:03}")).collect();
        let session =
            unis_app::LeftoverPreviewSession::from_report(&report_with_item_names(&off_names));
        view.update(cx, |view, cx| view.replace_session(session, cx));
        view.read_with(cx, |view, _| {
            assert!(view.exit_rows.is_empty(), "off removes rows immediately");
            assert!(
                view.pending_row_entries.is_empty(),
                "off starts no row entries"
            );
        });
        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            assert!(view.row_entries.is_empty());
            assert_eq!(
                view.visible_rows.len(),
                6,
                "four items plus the decision and inferred-app headers"
            );
        });
        cx.update(|window, cx| {
            assert_eq!(window.find_all("leftover-item-0").len(), 1);
            assert_eq!(window.simulate_next_frame(cx), 0);
        });
    }

    #[test]
    fn selection_summary_switches_to_no_selection_copy() {
        let mut summary = LeftoverSelectionSummary {
            selected_count: 0,
            selected_safe: 0,
            selected_review: 0,
            total_safe: 2,
            total_review: 1,
            total_protected: 0,
            selected_bytes: 0,
        };
        assert_eq!(
            selected_summary_text(&summary, Locale::En.strings()),
            "No items selected"
        );
        summary.selected_count = 1;
        summary.selected_bytes = 2048;
        assert_eq!(
            selected_summary_text(&summary, Locale::En.strings()),
            "1 selected, about 2 KB"
        );
        assert_eq!(
            selected_summary_text(&summary, Locale::ZhCn.strings()),
            "已选择 1 项，约 2 KB"
        );
    }
}
