//! Cleanup page: leftover scanning, broken-reference cleanup, and shared-runtime advisor.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    Disableable as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    switch::Switch,
    v_flex, v_virtual_list,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use unis_app::{AuxScanError, BrokenRefScanPhase, BrokenRefScanProgress, RuntimeAnalysisProgress};
use unis_core::{
    BrokenRefCandidate, BrokenRefCleanupOutcome, BrokenRefKind, BrokenRefSweepReport,
    EffectiveMotion, RuntimeAdvisory, RuntimeAdvisoryStatus,
};

use crate::components::{
    ActionTone, action_button, icon_input, loading_spinner, notice_presentation, pill, state_view,
};
use crate::group_list::{
    CollapsePhase, GroupCollapseMotion, GroupMotionFrame, GroupedList, descendant_range,
    pinned_row, scaled_layout,
};
use crate::i18n::Strings;
use crate::inventory::{InventoryView, LeftoverRescan};
use crate::scroll_motion::{SCROLLBAR_GUTTER, SmoothScroll, vertical_scrollbar_overlay};
use crate::task::{NoticeTone, ScanRetry, TaskOutcome, TaskStage};
use crate::theme::{self, metrics};

const MAX_REFERENCING_APPS_SHOWN: usize = 6;
const CLEANUP_RAIL_WIDTH: f32 = 184.;
const SKIPPED_PANEL_HEADER_HEIGHT: f32 = 36.;
const SKIPPED_PANEL_HEIGHT: f32 = 132.;
const BROKEN_REF_ROW_HEIGHT: f32 = 96.;
const BROKEN_GROUP_HEADER_HEIGHT: f32 = 40.;
const RUNTIME_ROW_HEIGHT: f32 = 92.;
const RUNTIME_GROUP_HEADER_HEIGHT: f32 = 40.;
const CLEANUP_SECTION_HEADER_PADDING_X: Pixels = metrics::SPACE_5;

const BROKEN_REF_KIND_ORDER: [BrokenRefKind; 4] = [
    BrokenRefKind::UserPathEntry,
    BrokenRefKind::ShellContextVerb,
    BrokenRefKind::UrlProtocolHandler,
    BrokenRefKind::FirewallRule,
];

#[derive(Clone, Copy)]
pub(crate) enum BrokenRefListRow {
    Group { kind: BrokenRefKind, count: usize },
    Item { index: usize },
}

impl BrokenRefListRow {
    fn height(self) -> Pixels {
        match self {
            Self::Group { .. } => px(BROKEN_GROUP_HEADER_HEIGHT),
            Self::Item { .. } => px(BROKEN_REF_ROW_HEIGHT),
        }
    }

    fn level(self) -> u8 {
        match self {
            Self::Group { .. } => 0,
            Self::Item { .. } => 1,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum RuntimeListRow {
    Group {
        status: RuntimeAdvisoryStatus,
        count: usize,
    },
    Item {
        index: usize,
    },
}

impl RuntimeListRow {
    fn height(self) -> Pixels {
        match self {
            Self::Group { .. } => px(RUNTIME_GROUP_HEADER_HEIGHT),
            Self::Item { .. } => px(RUNTIME_ROW_HEIGHT),
        }
    }

    fn level(self) -> u8 {
        match self {
            Self::Group { .. } => 0,
            Self::Item { .. } => 1,
        }
    }
}

#[derive(Clone)]
pub(crate) struct BrokenRefGroupMotion {
    motion: GroupCollapseMotion,
    kind: BrokenRefKind,
}

#[derive(Clone)]
pub(crate) struct RuntimeGroupMotion {
    motion: GroupCollapseMotion,
    status: RuntimeAdvisoryStatus,
}

enum AuxScanEvent<Progress, Report> {
    Progress(Progress),
    Finished(Result<Report, AuxScanError>),
}

/// One of the three tools hosted by the Cleanup page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub(crate) enum CleanupSection {
    #[default]
    Leftovers,
    BrokenReferences,
    Runtimes,
}

/// One-shot motion for switching cleanup tools. Direction is `1.0` when moving
/// down the rail and `-1.0` when moving back up.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CleanupSectionMotion {
    pub(crate) started_at: Instant,
    pub(crate) direction: f32,
}

impl CleanupSection {
    const PRIMARY: [Self; 3] = [Self::Leftovers, Self::BrokenReferences, Self::Runtimes];

    fn id(self) -> &'static str {
        match self {
            Self::Leftovers => "cleanup-section-leftovers",
            Self::BrokenReferences => "cleanup-section-broken",
            Self::Runtimes => "cleanup-section-runtimes",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Leftovers => IconName::ScanSearch,
            Self::BrokenReferences => IconName::Unlink,
            Self::Runtimes => IconName::Cpu,
        }
    }

    fn label(self, strings: &'static Strings) -> &'static str {
        match self {
            Self::Leftovers => &strings.scan_uninstalled,
            Self::BrokenReferences => &strings.cleanup_broken_title,
            Self::Runtimes => &strings.cleanup_runtimes_title,
        }
    }

    fn index(self) -> usize {
        Self::PRIMARY
            .iter()
            .position(|candidate| *candidate == self)
            .unwrap_or(0)
    }
}

impl InventoryView {
    fn broken_ref_scanning(&self) -> bool {
        matches!(
            self.tasks.active().map(|task| task.stage()),
            Some(TaskStage::BrokenRefScan(_))
        )
    }

    fn runtime_scanning(&self) -> bool {
        matches!(
            self.tasks.active().map(|task| task.stage()),
            Some(TaskStage::RuntimeAnalysis(_))
        )
    }

    pub(crate) fn rebuild_broken_ref_list(&mut self) {
        let mut rows = Vec::new();
        let mut header_rows = Vec::new();
        if let Some(report) = &self.sweep_report {
            for kind in BROKEN_REF_KIND_ORDER {
                let indices = report
                    .broken
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.kind == kind)
                    .map(|(index, _)| index)
                    .collect::<Vec<_>>();
                if indices.is_empty() {
                    continue;
                }
                header_rows.push(rows.len());
                rows.push(BrokenRefListRow::Group {
                    kind,
                    count: indices.len(),
                });
                if !self
                    .broken_ref_collapsed_groups
                    .contains(broken_kind_slug(kind))
                {
                    rows.extend(
                        indices
                            .into_iter()
                            .map(|index| BrokenRefListRow::Item { index }),
                    );
                }
            }
        }
        self.cleanup_broken_list = GroupedList::new(rows, header_rows, |row| row.height());
    }

    pub(crate) fn rebuild_runtime_list(&mut self) {
        let mut rows = Vec::new();
        let mut header_rows = Vec::new();
        if let Some(advisories) = &self.runtime_advisories {
            for status in [
                RuntimeAdvisoryStatus::ReferencedByApps,
                RuntimeAdvisoryStatus::NoStaticReferenceFound,
            ] {
                let indices = advisories
                    .iter()
                    .enumerate()
                    .filter(|(_, advisory)| advisory.status == status)
                    .map(|(index, _)| index)
                    .collect::<Vec<_>>();
                if indices.is_empty() {
                    continue;
                }
                header_rows.push(rows.len());
                rows.push(RuntimeListRow::Group {
                    status,
                    count: indices.len(),
                });
                if !self
                    .runtime_collapsed_groups
                    .contains(runtime_status_slug(status))
                {
                    rows.extend(
                        indices
                            .into_iter()
                            .map(|index| RuntimeListRow::Item { index }),
                    );
                }
            }
        }
        self.cleanup_runtime_list = GroupedList::new(rows, header_rows, |row| row.height());
    }

    fn broken_ref_group_is_collapsed(&self, kind: BrokenRefKind) -> bool {
        self.broken_ref_collapsed_groups
            .contains(broken_kind_slug(kind))
            || self.broken_ref_group_motion.as_ref().is_some_and(|active| {
                active.kind == kind && active.motion.phase == CollapsePhase::Collapsing
            })
    }

    fn runtime_group_is_collapsed(&self, status: RuntimeAdvisoryStatus) -> bool {
        self.runtime_collapsed_groups
            .contains(runtime_status_slug(status))
            || self.runtime_group_motion.as_ref().is_some_and(|active| {
                active.status == status && active.motion.phase == CollapsePhase::Collapsing
            })
    }

    fn finish_broken_ref_group_motion(&mut self) {
        let Some(active) = self.broken_ref_group_motion.take() else {
            return;
        };
        if active.motion.phase == CollapsePhase::Collapsing {
            self.broken_ref_collapsed_groups
                .insert(broken_kind_slug(active.kind));
            self.rebuild_broken_ref_list();
        }
    }

    fn finish_runtime_group_motion(&mut self) {
        let Some(active) = self.runtime_group_motion.take() else {
            return;
        };
        if active.motion.phase == CollapsePhase::Collapsing {
            self.runtime_collapsed_groups
                .insert(runtime_status_slug(active.status));
            self.rebuild_runtime_list();
        }
    }

    fn advance_broken_ref_group_motion(
        &mut self,
        now: Instant,
        level: EffectiveMotion,
        spec: theme::MotionSpec,
    ) -> Option<(std::ops::Range<usize>, GroupMotionFrame)> {
        let active = self.broken_ref_group_motion.as_ref()?;
        let range = active.motion.range.clone();
        let frame = active.motion.frame(now, level, spec);
        if frame.active {
            Some((range, frame))
        } else {
            self.finish_broken_ref_group_motion();
            None
        }
    }

    fn finish_broken_ref_skipped_motion(&mut self) {
        let Some(active) = self.broken_ref_skipped_motion.take() else {
            return;
        };
        if active.phase == CollapsePhase::Collapsing {
            self.broken_ref_skipped_open = false;
        }
    }

    fn advance_broken_ref_skipped_motion(
        &mut self,
        now: Instant,
        level: EffectiveMotion,
        spec: theme::MotionSpec,
    ) -> Option<GroupMotionFrame> {
        let active = self.broken_ref_skipped_motion.as_ref()?;
        let frame = active.frame(now, level, spec);
        if frame.active {
            Some(frame)
        } else {
            self.finish_broken_ref_skipped_motion();
            None
        }
    }

    fn toggle_broken_ref_skipped(&mut self, cx: &mut Context<Self>) {
        let key = "skipped".to_string();
        let level = self.resolved_appearance.motion;
        let spec = theme::motion_spec(level);
        let now = cx.background_executor().now();

        if let Some(active) = self.broken_ref_skipped_motion.clone() {
            if active.key == key {
                let frame = active.frame(now, level, spec);
                if frame.active {
                    self.broken_ref_skipped_motion = Some(GroupCollapseMotion::new(
                        key,
                        active.range,
                        active.phase.reversed(),
                        now,
                        frame.height_scale,
                        frame.opacity,
                    ));
                    cx.notify();
                    return;
                }
            }
            self.finish_broken_ref_skipped_motion();
        }

        let open = self.broken_ref_skipped_open;
        if spec.group_settle.is_zero() {
            self.broken_ref_skipped_open = !open;
        } else if open {
            let frame = GroupMotionFrame::fully_open();
            self.broken_ref_skipped_motion = Some(GroupCollapseMotion::new(
                key,
                0..0,
                CollapsePhase::Collapsing,
                now,
                frame.height_scale,
                frame.opacity,
            ));
        } else {
            self.broken_ref_skipped_open = true;
            let frame = GroupMotionFrame::entering();
            self.broken_ref_skipped_motion = Some(GroupCollapseMotion::new(
                key,
                0..0,
                CollapsePhase::Expanding,
                now,
                frame.height_scale,
                frame.opacity,
            ));
        }
        cx.notify();
    }

    fn advance_runtime_group_motion(
        &mut self,
        now: Instant,
        level: EffectiveMotion,
        spec: theme::MotionSpec,
    ) -> Option<(std::ops::Range<usize>, GroupMotionFrame)> {
        let active = self.runtime_group_motion.as_ref()?;
        let range = active.motion.range.clone();
        let frame = active.motion.frame(now, level, spec);
        if frame.active {
            Some((range, frame))
        } else {
            self.finish_runtime_group_motion();
            None
        }
    }

    fn toggle_broken_ref_group(&mut self, kind: BrokenRefKind, cx: &mut Context<Self>) {
        let key = broken_kind_slug(kind).to_string();
        let level = self.resolved_appearance.motion;
        let spec = theme::motion_spec(level);
        let now = cx.background_executor().now();

        if let Some(active) = self.broken_ref_group_motion.clone() {
            if active.motion.key == key {
                let frame = active.motion.frame(now, level, spec);
                if frame.active {
                    self.broken_ref_group_motion = Some(BrokenRefGroupMotion {
                        motion: GroupCollapseMotion::new(
                            key,
                            active.motion.range,
                            active.motion.phase.reversed(),
                            now,
                            frame.height_scale,
                            frame.opacity,
                        ),
                        kind: active.kind,
                    });
                    cx.notify();
                    return;
                }
            }
            self.finish_broken_ref_group_motion();
        }

        let collapsed = self
            .broken_ref_collapsed_groups
            .contains(broken_kind_slug(kind));
        if collapsed {
            self.broken_ref_collapsed_groups
                .remove(broken_kind_slug(kind));
            self.rebuild_broken_ref_list();
        }
        let Some(header) = self.cleanup_broken_list.rows.iter().position(|row| {
            matches!(row, BrokenRefListRow::Group { kind: row_kind, .. } if *row_kind == kind)
        }) else {
            cx.notify();
            return;
        };
        let range = descendant_range(&self.cleanup_broken_list.rows, header, |row| row.level());
        if spec.group_settle.is_zero() {
            if !collapsed {
                self.broken_ref_collapsed_groups
                    .insert(broken_kind_slug(kind));
                self.rebuild_broken_ref_list();
            }
        } else if collapsed {
            self.broken_ref_group_motion = Some(BrokenRefGroupMotion {
                motion: GroupCollapseMotion::new(
                    key,
                    range,
                    CollapsePhase::Expanding,
                    now,
                    GroupMotionFrame::entering().height_scale,
                    GroupMotionFrame::entering().opacity,
                ),
                kind,
            });
        } else {
            let open = GroupMotionFrame::fully_open();
            self.broken_ref_group_motion = Some(BrokenRefGroupMotion {
                motion: GroupCollapseMotion::new(
                    key,
                    range,
                    CollapsePhase::Collapsing,
                    now,
                    open.height_scale,
                    open.opacity,
                ),
                kind,
            });
        }
        cx.notify();
    }

    fn broken_ref_group_selection_counts(&self, kind: BrokenRefKind) -> (usize, usize) {
        let Some(report) = self.sweep_report.as_ref() else {
            return (0, 0);
        };
        let mut selectable = 0;
        let mut selected = 0;
        for item in report
            .broken
            .iter()
            .filter(|item| item.kind == kind && item.actionable)
        {
            selectable += 1;
            if self.broken_ref_selection.contains(&item.id) {
                selected += 1;
            }
        }
        (selected, selectable)
    }

    fn set_broken_ref_group_selected(
        &mut self,
        kind: BrokenRefKind,
        selected: bool,
        cx: &mut Context<Self>,
    ) {
        let ids = self
            .sweep_report
            .as_ref()
            .map(|report| {
                report
                    .broken
                    .iter()
                    .filter(|item| item.kind == kind && item.actionable)
                    .map(|item| item.id.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for id in ids {
            if selected {
                self.broken_ref_selection.insert(id);
            } else {
                self.broken_ref_selection.remove(&id);
            }
        }
        cx.notify();
    }

    fn clean_broken_ref_group(
        &mut self,
        kind: BrokenRefKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let candidates = self
            .sweep_report
            .as_ref()
            .map(|report| {
                report
                    .broken
                    .iter()
                    .filter(|item| item.kind == kind && item.actionable)
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if candidates.is_empty() {
            return;
        }
        self.open_broken_ref_cleanup_confirm(candidates, window, cx);
    }

    fn toggle_runtime_group(&mut self, status: RuntimeAdvisoryStatus, cx: &mut Context<Self>) {
        let key = runtime_status_slug(status).to_string();
        let level = self.resolved_appearance.motion;
        let spec = theme::motion_spec(level);
        let now = cx.background_executor().now();

        if let Some(active) = self.runtime_group_motion.clone() {
            if active.motion.key == key {
                let frame = active.motion.frame(now, level, spec);
                if frame.active {
                    self.runtime_group_motion = Some(RuntimeGroupMotion {
                        motion: GroupCollapseMotion::new(
                            key,
                            active.motion.range,
                            active.motion.phase.reversed(),
                            now,
                            frame.height_scale,
                            frame.opacity,
                        ),
                        status: active.status,
                    });
                    cx.notify();
                    return;
                }
            }
            self.finish_runtime_group_motion();
        }

        let collapsed = self
            .runtime_collapsed_groups
            .contains(runtime_status_slug(status));
        if collapsed {
            self.runtime_collapsed_groups
                .remove(runtime_status_slug(status));
            self.rebuild_runtime_list();
        }
        let Some(header) = self.cleanup_runtime_list.rows.iter().position(|row| {
            matches!(row, RuntimeListRow::Group { status: row_status, .. } if *row_status == status)
        }) else {
            cx.notify();
            return;
        };
        let range = descendant_range(&self.cleanup_runtime_list.rows, header, |row| row.level());
        if spec.group_settle.is_zero() {
            if !collapsed {
                self.runtime_collapsed_groups
                    .insert(runtime_status_slug(status));
                self.rebuild_runtime_list();
            }
        } else if collapsed {
            self.runtime_group_motion = Some(RuntimeGroupMotion {
                motion: GroupCollapseMotion::new(
                    key,
                    range,
                    CollapsePhase::Expanding,
                    now,
                    GroupMotionFrame::entering().height_scale,
                    GroupMotionFrame::entering().opacity,
                ),
                status,
            });
        } else {
            let open = GroupMotionFrame::fully_open();
            self.runtime_group_motion = Some(RuntimeGroupMotion {
                motion: GroupCollapseMotion::new(
                    key,
                    range,
                    CollapsePhase::Collapsing,
                    now,
                    open.height_scale,
                    open.opacity,
                ),
                status,
            });
        }
        cx.notify();
    }

    pub(crate) fn render_cleanup_page(
        &mut self,
        strings: &'static Strings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = theme::tokens(cx);
        let header = h_flex()
            .flex_shrink_0()
            .w_full()
            .items_center()
            .justify_between()
            .gap(metrics::SPACE_4)
            .border_b_1()
            .border_color(tokens.border)
            .bg(theme::page_background(&self.resolved_appearance, &tokens))
            .px(CLEANUP_SECTION_HEADER_PADDING_X)
            .py(metrics::SPACE_2)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .min_w_0()
                    .child(
                        Icon::new(IconName::BrushCleaning)
                            .with_size(metrics::ICON_MD)
                            .text_color(tokens.accent),
                    )
                    .child(
                        div()
                            .text_size(metrics::FONT_LG)
                            .font_semibold()
                            .text_color(tokens.text)
                            .child(strings.cleanup_title.clone()),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
                    .line_clamp(1)
                    .child(strings.cleanup_intro.clone()),
            );

        let rail = self.render_cleanup_rail(strings, &tokens, cx);
        let section = match self.cleanup_section {
            CleanupSection::Leftovers => self.render_scan_leftovers_card(strings, &tokens, cx),
            CleanupSection::BrokenReferences => {
                self.render_broken_refs_card(strings, &tokens, window, cx)
            }
            CleanupSection::Runtimes => self.render_runtimes_card(strings, &tokens, window, cx),
        };

        let spec = theme::motion_spec(self.resolved_appearance.motion);
        let now = cx.background_executor().now();
        let mut content_opacity = 1.0;
        let mut content_offset = px(0.);
        if let Some(motion) = self.cleanup_motion {
            let progress = theme::motion_progress(motion.started_at, now, spec.content_fade);
            if progress >= 1.0 || spec.content_fade.is_zero() {
                self.cleanup_motion = None;
            } else {
                theme::request_render_frame(window, cx.entity().entity_id());
                let eased = theme::ease_out_cubic(progress);
                content_opacity = theme::entrance_opacity(eased);
                content_offset = spec.content_offset * (1.0 - eased) * motion.direction;
            }
        }
        let content = v_flex()
            .id("cleanup-content")
            .test_support()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .relative()
            .overflow_hidden()
            .opacity(content_opacity)
            .left(content_offset)
            .child(section);

        let content_row = h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_stretch()
            .overflow_hidden()
            .child(rail)
            .child(content);

        v_flex()
            .id("cleanup-page")
            .test_support()
            .size_full()
            .min_h_0()
            .bg(theme::page_background(&self.resolved_appearance, &tokens))
            .child(header)
            .child(content_row)
            .into_any_element()
    }

    pub(crate) fn select_cleanup_section(
        &mut self,
        section: CleanupSection,
        cx: &mut Context<Self>,
    ) {
        if self.cleanup_section == section {
            return;
        }
        self.apply_cleanup_section(section, cx);
        if self.page == crate::inventory::InventoryPage::Cleanup {
            self.record_navigation(crate::inventory::InventoryLocation::Cleanup(section));
        }
    }

    pub(crate) fn apply_cleanup_section(
        &mut self,
        section: CleanupSection,
        cx: &mut Context<Self>,
    ) {
        if self.cleanup_section == section {
            return;
        }
        let previous_index = self.cleanup_section.index();
        let next_index = section.index();
        self.cleanup_section = section;
        let spec = theme::motion_spec(self.resolved_appearance.motion);
        self.cleanup_motion = (!spec.content_fade.is_zero()).then_some(CleanupSectionMotion {
            started_at: cx.background_executor().now(),
            direction: if next_index >= previous_index {
                1.0
            } else {
                -1.0
            },
        });
        cx.notify();
    }

    fn render_cleanup_rail(
        &self,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rail = v_flex()
            .id("cleanup-section-rail")
            .test_support()
            .w(px(CLEANUP_RAIL_WIDTH))
            .flex_shrink_0()
            .h_full()
            .border_r_1()
            .border_color(tokens.border)
            .bg(tokens.chrome)
            .px(metrics::SPACE_2)
            .py(metrics::SPACE_3)
            .gap(px(2.));

        for section in CleanupSection::PRIMARY {
            rail = rail.child(self.render_cleanup_rail_item(section, strings, tokens, cx));
        }

        rail.into_any_element()
    }

    fn render_cleanup_rail_item(
        &self,
        section: CleanupSection,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.cleanup_section == section;
        h_flex()
            .id(section.id())
            .test_support()
            .cursor_pointer()
            .w_full()
            .items_center()
            .gap(metrics::SPACE_2)
            .rounded(metrics::RADIUS_MD)
            .px(metrics::SPACE_3)
            .py(metrics::SPACE_2)
            .bg(if active {
                tokens.accent_subtle
            } else {
                tokens.clear
            })
            .text_size(metrics::FONT_SM)
            .when(active, |this| {
                this.font_semibold().text_color(tokens.accent_text)
            })
            .when(!active, |this| {
                this.text_color(tokens.text)
                    .hover(|hover| hover.bg(tokens.hover))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_cleanup_section(section, cx);
            }))
            .child(
                Icon::new(section.icon())
                    .with_size(metrics::ICON_SM)
                    .text_color(if active {
                        tokens.accent
                    } else {
                        tokens.text_muted
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(section.label(strings)),
            )
            .into_any_element()
    }

    fn render_scan_leftovers_card(
        &self,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cached = self.has_cached_global_scan();
        let inline_review = self.cleanup_leftover_review.clone();
        let busy = self.tasks.active().is_some();
        let global_review_active = inline_review
            .as_ref()
            .is_some_and(|review| matches!(review.rescan, LeftoverRescan::Global));
        let global_label = if global_review_active {
            strings.scan_global_rescan.clone()
        } else if inline_review.is_none() && cached {
            strings.scan_global_view_cached.clone()
        } else {
            strings.scan_global_action.clone()
        };
        let global_button = action_button("scan-global", global_label.clone(), ActionTone::Primary)
            .icon(IconName::Monitor)
            .disabled(busy)
            .tooltip(strings.scan_global_hint.clone())
            .accessibility_label(global_label)
            .on_click(cx.listener(|this, _, window, cx| this.submit_global_scan(window, cx)));
        let exact_open = self.cleanup_exact_scan_open;
        let exact_label = if exact_open {
            strings.scan_exact_toggle_hide.clone()
        } else {
            strings.scan_exact_title.clone()
        };
        let exact_toggle = action_button(
            "cleanup-exact-toggle",
            exact_label.clone(),
            ActionTone::Quiet,
        )
        .icon(IconName::Search)
        .tooltip(strings.scan_exact_match_hint.clone())
        .accessibility_label(exact_label)
        .disabled(busy)
        .on_click(cx.listener(|this, _, window, cx| this.toggle_cleanup_exact_scan(window, cx)));
        let header_actions = h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(metrics::SPACE_2)
            .child(exact_toggle)
            .child(global_button)
            .into_any_element();
        let heading_hint = if inline_review.is_some() {
            String::new()
        } else if cached {
            strings.scan_global_cached_hint.clone()
        } else {
            strings.scan_dialog_body.clone()
        };
        let heading = cleanup_section_header(
            IconName::ScanSearch,
            strings.scan_uninstalled.clone(),
            heading_hint,
            header_actions,
            tokens,
        );

        let mut exact = v_flex()
            .id("cleanup-scan-exact-section")
            .test_support()
            .w_full()
            .gap(metrics::SPACE_2)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .child(
                        div()
                            .id("scan-target-input")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .child(icon_input(
                                &self.scan_target_input,
                                strings.scan_target_label.clone(),
                                IconName::Search,
                                tokens,
                            )),
                    )
                    .child(
                        Button::new("cleanup-scan-exact")
                            .secondary()
                            .small()
                            .icon(IconName::Search)
                            .label(strings.scan_start.clone())
                            .tooltip(strings.scan_exact_match_hint.clone())
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_cleanup_target_scan(window, cx)
                            })),
                    ),
            );
        if let Some(error) = &self.scan_target_error {
            exact = exact.child(
                h_flex()
                    .id("cleanup-scan-error")
                    .test_support()
                    .items_start()
                    .gap(metrics::SPACE_2)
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

        let mut section = v_flex()
            .id("cleanup-scan-card")
            .test_support()
            .w_full()
            .h_full()
            .min_h_0()
            .child(heading);
        if exact_open {
            section = section.child(
                v_flex()
                    .flex_shrink_0()
                    .w_full()
                    .px(CLEANUP_SECTION_HEADER_PADDING_X)
                    .pb(metrics::SPACE_1)
                    .child(exact),
            );
        }

        if let Some(review) = inline_review {
            let alerts = self.render_leftover_alerts(
                &review.app_name,
                review.reboot_required,
                &review.rescan,
                &review.cleanup,
                strings,
                tokens,
            );
            if !alerts.is_empty() {
                section = section.child(
                    v_flex()
                        .flex_shrink_0()
                        .w_full()
                        .gap(metrics::SPACE_1)
                        .px(CLEANUP_SECTION_HEADER_PADDING_X)
                        .pb(metrics::SPACE_1)
                        .children(alerts),
                );
            }
            let selected = review.view.read(cx).session().summary().selected_count;
            let cleanup_label = if selected == 0 {
                strings.leftover_cleanup_action.clone()
            } else {
                Strings::fill(
                    &strings.leftover_cleanup_action_count,
                    &[("count", &selected.to_string())],
                )
            };
            let footer = panel_footer_band(tokens)
                .id("cleanup-leftover-footer")
                .test_support()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(metrics::SPACE_2)
                .child(
                    action_button(
                        "leftover-done",
                        strings.leftover_cleanup_done.clone(),
                        ActionTone::Secondary,
                    )
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.dismiss_cleanup_inline_review(cx))),
                )
                .child(
                    action_button(
                        "leftover-rescan",
                        strings.leftover_refresh_action.clone(),
                        ActionTone::Secondary,
                    )
                    .icon(IconName::RefreshCw)
                    .tooltip(strings.leftover_refresh_tooltip.clone())
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.request_inline_leftover_rescan(window, cx)
                    })),
                )
                .child(
                    action_button(
                        "clean-leftovers",
                        cleanup_label.clone(),
                        ActionTone::Warning,
                    )
                    .icon(IconName::Trash)
                    .disabled(selected == 0 || busy)
                    .accessibility_label(cleanup_label)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.request_cleanup_from_inline(window, cx)
                    })),
                )
                .into_any_element();
            let result = v_flex()
                .id("cleanup-leftover-result")
                .test_support()
                .relative()
                .w_full()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .rounded(metrics::RADIUS_MD)
                .border_1()
                .border_color(tokens.border)
                .bg(tokens.surface)
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(review.view.into_any_element()),
                )
                .child(footer);
            section = section.child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .px(CLEANUP_SECTION_HEADER_PADDING_X)
                    .pb(metrics::SPACE_2)
                    .child(result),
            );
        } else {
            let idle = state_view(
                IconName::ScanSearch,
                tokens.accent,
                tokens,
                strings.cleanup_leftovers_idle_title.clone(),
                strings.cleanup_leftovers_idle_body.clone(),
            );
            section = section.child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .px(CLEANUP_SECTION_HEADER_PADDING_X)
                    .pb(metrics::SPACE_2)
                    .child(result_container_fill(
                        "cleanup-leftover-result",
                        tokens,
                        vec![idle.into_any_element()],
                    )),
            );
        }
        section.into_any_element()
    }

    fn render_broken_refs_card(
        &mut self,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let motion_level = self.resolved_appearance.motion;
        let motion_spec = theme::motion_spec(motion_level);
        let now = cx.background_executor().now();
        let group_frame = self.advance_broken_ref_group_motion(now, motion_level, motion_spec);
        let skipped_frame = self.advance_broken_ref_skipped_motion(now, motion_level, motion_spec);
        if group_frame.is_some() || skipped_frame.is_some() {
            theme::request_render_frame(window, cx.entity().entity_id());
        }
        let scanning = self.broken_ref_scanning();
        let busy = self.tasks.active().is_some();
        let intel = &self.settings.intelligence;
        let include_firewall = intel.sweep_include_firewall_rules;
        let skip_offline = intel.sweep_skip_offline_drives;
        let scan_label = if self.sweep_report.is_some() {
            strings.cleanup_broken_rescan.clone()
        } else {
            strings.cleanup_broken_scan.clone()
        };
        let scan_button = action_button("cleanup-scan-broken", scan_label, ActionTone::Primary)
            .icon(IconName::ScanSearch)
            .loading(scanning)
            .disabled(busy)
            .on_click(cx.listener(|this, _, _, cx| this.start_broken_ref_scan(cx)));

        let heading = cleanup_section_header(
            IconName::Unlink,
            strings.cleanup_broken_title.clone(),
            strings.cleanup_broken_hint.clone(),
            scan_button.into_any_element(),
            tokens,
        );

        let options = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(metrics::SPACE_3)
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.))
                    .rounded(metrics::RADIUS_MD)
                    .bg(tokens.muted)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Switch::new("cleanup-firewall")
                            .checked(include_firewall)
                            .disabled(scanning)
                            .label(strings.cleanup_broken_firewall.clone())
                            .tooltip(strings.cleanup_broken_firewall_hint.clone())
                            .accessibility_label(strings.cleanup_broken_firewall.clone())
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.settings.intelligence.sweep_include_firewall_rules = *checked;
                                this.note_settings_changed(cx);
                            })),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.))
                    .rounded(metrics::RADIUS_MD)
                    .bg(tokens.muted)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        Switch::new("cleanup-skip-offline")
                            .checked(skip_offline)
                            .disabled(scanning)
                            .label(strings.cleanup_broken_skip_offline.clone())
                            .tooltip(strings.cleanup_broken_skip_offline_hint.clone())
                            .accessibility_label(strings.cleanup_broken_skip_offline.clone())
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.settings.intelligence.sweep_skip_offline_drives = *checked;
                                this.note_settings_changed(cx);
                            })),
                    ),
            );

        let mut section = v_flex()
            .id("cleanup-broken-card")
            .test_support()
            .w_full()
            .h_full()
            .min_h_0()
            .child(heading)
            .child(
                v_flex()
                    .flex_shrink_0()
                    .w_full()
                    .px(CLEANUP_SECTION_HEADER_PADDING_X)
                    .pb(metrics::SPACE_3)
                    .child(options),
            );

        if scanning && self.sweep_report.is_some() {
            section = section.child(
                v_flex()
                    .flex_shrink_0()
                    .w_full()
                    .px(CLEANUP_SECTION_HEADER_PADDING_X)
                    .pb(metrics::SPACE_3)
                    .child(scanning_row(
                        "cleanup-broken-rescanning",
                        strings.cleanup_broken_scanning.clone(),
                        tokens,
                    )),
            );
        }

        let result = if let Some(report) = self.sweep_report.as_ref() {
            let stale = self.sweep_report_options != Some((include_firewall, skip_offline));
            self.render_broken_refs_report(
                report,
                stale,
                group_frame,
                skipped_frame,
                strings,
                tokens,
                cx,
            )
        } else if scanning {
            result_container_fill(
                "cleanup-broken-result",
                tokens,
                vec![
                    div()
                        .id("cleanup-broken-scanning")
                        .test_support()
                        .size_full()
                        .child(state_view(
                            IconName::ScanSearch,
                            tokens.accent,
                            tokens,
                            strings.cleanup_broken_scanning.clone(),
                            strings.scan_progress_body.clone(),
                        ))
                        .into_any_element(),
                ],
            )
        } else {
            let idle = state_view(
                IconName::Unlink,
                tokens.accent,
                tokens,
                strings.cleanup_broken_idle_title.clone(),
                strings.cleanup_broken_idle_body.clone(),
            );
            result_container_fill(
                "cleanup-broken-result",
                tokens,
                vec![
                    div()
                        .id("cleanup-broken-idle")
                        .test_support()
                        .size_full()
                        .child(idle)
                        .into_any_element(),
                ],
            )
        };

        section = section.child(
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .px(CLEANUP_SECTION_HEADER_PADDING_X)
                .pb(metrics::SPACE_3)
                .child(result),
        );
        section.into_any_element()
    }

    fn render_broken_refs_report(
        &self,
        report: &Rc<BrokenRefSweepReport>,
        stale: bool,
        group_frame: Option<(std::ops::Range<usize>, GroupMotionFrame)>,
        skipped_frame: Option<GroupMotionFrame>,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.tasks.active().is_some();
        let summary = Strings::fill(
            &strings.cleanup_broken_summary,
            &[
                ("scanned", &report.scanned_count.to_string()),
                ("broken", &report.broken.len().to_string()),
                (
                    "skipped",
                    &report.skipped_offline_or_removable.len().to_string(),
                ),
            ],
        );
        let mut sections = v_flex()
            .id("cleanup-sweep-result")
            .test_support()
            .w_full()
            .flex_1()
            .min_h_0()
            .gap(metrics::SPACE_3);

        if report.broken.is_empty() {
            let mut panel_children: Vec<AnyElement> = Vec::new();
            if stale {
                panel_children.push(result_notice_band(
                    "cleanup-broken-stale",
                    NoticeTone::Info,
                    strings.cleanup_broken_stale_title.clone(),
                    strings.cleanup_broken_stale_body.clone(),
                    tokens,
                ));
            }
            panel_children.push(
                div()
                    .id("cleanup-broken-empty")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .size_full()
                    .child(state_view(
                        IconName::CircleCheck,
                        tokens.success,
                        tokens,
                        strings.cleanup_broken_empty_title.clone(),
                        Strings::fill(
                            &strings.cleanup_broken_empty_body,
                            &[("scanned", &report.scanned_count.to_string())],
                        ),
                    ))
                    .into_any_element(),
            );
            sections = sections.child(result_container_fill(
                "cleanup-broken-result",
                tokens,
                panel_children,
            ));
        } else {
            let actionable_count = report.broken.iter().filter(|item| item.actionable).count();
            let selected_count = report
                .broken
                .iter()
                .filter(|item| item.actionable && self.broken_ref_selection.contains(&item.id))
                .count();
            let selected_text = Strings::fill(
                &strings.cleanup_broken_selected,
                &[("count", &selected_count.to_string())],
            );
            let cleanup_label = if selected_count == 0 {
                strings.cleanup_broken_cleanup_action.clone()
            } else {
                Strings::fill(
                    &strings.cleanup_broken_cleanup_action_count,
                    &[("count", &selected_count.to_string())],
                )
            };
            let report_for_selection = report.clone();
            let report_for_cleanup = report.clone();
            let header = panel_header_band(tokens)
                .id("cleanup-broken-toolbar")
                .test_support()
                .child(
                    v_flex()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(metrics::FONT_SM)
                                .font_semibold()
                                .text_color(tokens.text)
                                .child(summary),
                        )
                        .child(
                            div()
                                .text_size(metrics::FONT_XS)
                                .text_color(tokens.text_muted)
                                .child(selected_text),
                        ),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .items_center()
                        .gap(metrics::SPACE_2)
                        .child(
                            Button::new("cleanup-broken-select-all")
                                .secondary()
                                .xsmall()
                                .label(strings.cleanup_broken_select_all.clone())
                                .disabled(actionable_count == 0)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.broken_ref_selection = report_for_selection
                                        .broken
                                        .iter()
                                        .filter(|item| item.actionable)
                                        .map(|item| item.id.clone())
                                        .collect();
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("cleanup-broken-clear-selection")
                                .ghost()
                                .xsmall()
                                .label(strings.cleanup_broken_clear_selection.clone())
                                .disabled(selected_count == 0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.broken_ref_selection.clear();
                                    cx.notify();
                                })),
                        )
                        .child(
                            action_button(
                                "cleanup-broken-cleanup-selected",
                                cleanup_label.clone(),
                                ActionTone::Warning,
                            )
                            .icon(IconName::Trash)
                            .xsmall()
                            .disabled(selected_count == 0 || busy)
                            .accessibility_label(cleanup_label)
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    let candidates = report_for_cleanup
                                        .broken
                                        .iter()
                                        .filter(|item| {
                                            item.actionable
                                                && this.broken_ref_selection.contains(&item.id)
                                        })
                                        .cloned()
                                        .collect();
                                    this.open_broken_ref_cleanup_confirm(candidates, window, cx);
                                },
                            )),
                        ),
                );

            let items = report.clone();
            let list_rows = self.cleanup_broken_list.rows.clone();
            let (row_sizes, row_tops) = match group_frame.as_ref() {
                Some((range, frame)) if frame.height_scale < 0.9999 => scaled_layout(
                    &self.cleanup_broken_list.sizes,
                    range.clone(),
                    frame.height_scale,
                ),
                _ => (
                    self.cleanup_broken_list.sizes.clone(),
                    self.cleanup_broken_list.tops.clone(),
                ),
            };
            let list_handle = self.cleanup_broken_scroll.clone();
            let base_handle = list_handle.base_handle().clone();
            let smooth = matches!(self.resolved_appearance.motion, EffectiveMotion::Full);
            let row_tokens = *tokens;
            let entity_id = cx.entity().entity_id();
            let pinned_overlay = pinned_row(
                -self.cleanup_broken_scroll.offset().y,
                &self.cleanup_broken_list.header_rows,
                &row_tops,
                &row_sizes,
            )
            .and_then(|pinned| {
                let BrokenRefListRow::Group { kind, count } = *list_rows.get(pinned.row)? else {
                    return None;
                };
                let header =
                    self.render_broken_group_header(kind, count, true, strings, tokens, cx);
                Some(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right(SCROLLBAR_GUTTER)
                        .h(px(BROKEN_GROUP_HEADER_HEIGHT))
                        .overflow_hidden()
                        .occlude()
                        .child(div().relative().top(pinned.slide).child(header))
                        .into_any_element(),
                )
            });
            let entity = cx.entity();
            let row_render_sizes = row_sizes.clone();
            let group_frame_for_rows = group_frame.clone();
            let list = v_virtual_list(
                entity,
                "cleanup-broken-list",
                row_sizes,
                move |this, range, _window, cx| {
                    range
                        .filter_map(|index| {
                            let row = *list_rows.get(index)?;
                            let full_height = row.height();
                            let height = row_render_sizes
                                .get(index)
                                .map(|size| size.height)
                                .unwrap_or(full_height);
                            let in_group = group_frame_for_rows
                                .as_ref()
                                .is_some_and(|(range, _)| range.contains(&index));
                            let element = match row {
                                BrokenRefListRow::Group { kind, count } => this
                                    .render_broken_group_header(
                                        kind,
                                        count,
                                        false,
                                        strings,
                                        &row_tokens,
                                        cx,
                                    ),
                                BrokenRefListRow::Item { index: item_index } => {
                                    let item = items.broken.get(item_index)?;
                                    let selected = this.broken_ref_selection.contains(&item.id);
                                    this.render_broken_ref_row(
                                        item_index,
                                        item,
                                        selected,
                                        "cleanup-broken",
                                        strings,
                                        &row_tokens,
                                        cx,
                                    )
                                }
                            };
                            if in_group {
                                let opacity = group_frame_for_rows
                                    .as_ref()
                                    .map(|(_, frame)| frame.opacity)
                                    .unwrap_or(1.0);
                                Some(
                                    div()
                                        .w_full()
                                        .h(height)
                                        .flex_none()
                                        .overflow_hidden()
                                        .opacity(opacity)
                                        .child(
                                            div()
                                                .w_full()
                                                .h(full_height)
                                                .flex_none()
                                                .child(element),
                                        )
                                        .into_any_element(),
                                )
                            } else {
                                Some(element)
                            }
                        })
                        .collect::<Vec<_>>()
                },
            )
            .track_scroll(&list_handle)
            .size_full();
            let mut panel_children: Vec<AnyElement> = Vec::new();
            if stale {
                panel_children.push(result_notice_band(
                    "cleanup-broken-stale",
                    NoticeTone::Info,
                    strings.cleanup_broken_stale_title.clone(),
                    strings.cleanup_broken_stale_body.clone(),
                    tokens,
                ));
            }
            panel_children.push(header.into_any_element());
            panel_children.push(scrollable_result(
                "cleanup-broken-smooth-scroll",
                "cleanup-broken-scrollbar",
                "cleanup-broken-list-frame",
                base_handle,
                list,
                smooth,
                Some(entity_id),
                pinned_overlay,
            ));
            panel_children.push(
                panel_footer_band(tokens)
                    .child(panel_note(
                        IconName::Info,
                        strings.cleanup_broken_readonly_note.clone(),
                        tokens,
                    ))
                    .into_any_element(),
            );
            sections = sections.child(result_container_fill(
                "cleanup-broken-result",
                tokens,
                panel_children,
            ));
        }

        if !report.skipped_offline_or_removable.is_empty() {
            let skipped_open = self.broken_ref_skipped_open;
            let skipped_count = report.skipped_offline_or_removable.len();
            let skipped_collapsing = self
                .broken_ref_skipped_motion
                .as_ref()
                .is_some_and(|active| active.phase == CollapsePhase::Collapsing);
            let skipped_chevron_open = skipped_open && !skipped_collapsing;
            let (skipped_scale, skipped_opacity) = match skipped_frame {
                Some(frame) => (frame.height_scale, frame.opacity),
                None if skipped_open => (1.0, 1.0),
                None => (0.0, 0.0),
            };
            let toggle = h_flex()
                .id("cleanup-broken-skipped-toggle")
                .test_support()
                .w_full()
                .h(px(SKIPPED_PANEL_HEADER_HEIGHT))
                .flex_shrink_0()
                .items_center()
                .gap(metrics::SPACE_2)
                .px(metrics::SPACE_3)
                .bg(tokens.muted)
                .border_b_1()
                .border_color(tokens.border)
                .cursor_pointer()
                .hover(|hover| hover.bg(tokens.hover))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_broken_ref_skipped(cx)))
                .child(
                    Icon::new(if skipped_chevron_open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .with_size(metrics::ICON_SM)
                    .text_color(tokens.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(metrics::FONT_XS)
                        .font_semibold()
                        .text_color(tokens.text_muted)
                        .child(strings.cleanup_broken_skipped_title.clone()),
                )
                .child(pill(
                    skipped_count.to_string(),
                    tokens.surface,
                    tokens.text_muted,
                ));
            let skipped_expanded_height = (skipped_count as f32 * BROKEN_REF_ROW_HEIGHT)
                .min(SKIPPED_PANEL_HEIGHT - SKIPPED_PANEL_HEADER_HEIGHT);
            let skipped_height =
                SKIPPED_PANEL_HEADER_HEIGHT + skipped_expanded_height * skipped_scale;
            let mut skipped_children = vec![toggle.into_any_element()];
            if skipped_open {
                let skipped_items = report.clone();
                let row_sizes = self.cleanup_broken_skipped_row_sizes.clone();
                let list_handle = self.cleanup_broken_skipped_scroll.clone();
                let base_handle = list_handle.base_handle().clone();
                let smooth = matches!(self.resolved_appearance.motion, EffectiveMotion::Full);
                let row_tokens = *tokens;
                let entity = cx.entity();
                let list = v_virtual_list(
                    entity,
                    "cleanup-broken-skipped-list",
                    row_sizes,
                    move |this, range, _window, cx| {
                        range
                            .filter_map(|index| {
                                let item = skipped_items.skipped_offline_or_removable.get(index)?;
                                Some(this.render_broken_ref_row(
                                    index,
                                    item,
                                    false,
                                    "cleanup-broken-skipped",
                                    strings,
                                    &row_tokens,
                                    cx,
                                ))
                            })
                            .collect::<Vec<_>>()
                    },
                )
                .track_scroll(&list_handle)
                .size_full();
                skipped_children.push(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .opacity(skipped_opacity)
                        .child(scrollable_result(
                            "cleanup-broken-skipped-smooth-scroll",
                            "cleanup-broken-skipped-scrollbar",
                            "cleanup-broken-skipped-list-frame",
                            base_handle,
                            list,
                            smooth,
                            None,
                            None,
                        ))
                        .into_any_element(),
                );
            }
            let skipped_panel = result_container(
                "cleanup-broken-skipped-result",
                tokens,
                skipped_height,
                skipped_children,
            );
            let skipped = v_flex()
                .id("cleanup-broken-skipped")
                .test_support()
                .w_full()
                .child(skipped_panel);
            sections = sections.child(skipped);
        }

        sections.into_any_element()
    }

    fn render_broken_group_header(
        &self,
        kind: BrokenRefKind,
        count: usize,
        pinned: bool,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slug = broken_kind_slug(kind);
        let collapsed = self.broken_ref_group_is_collapsed(kind);
        let id = if pinned {
            format!("cleanup-broken-group-pinned-{slug}")
        } else {
            format!("cleanup-broken-group-{slug}")
        };
        let control_prefix = id.clone();
        let (selected_count, selectable_count) = self.broken_ref_group_selection_counts(kind);
        let all_selected = selectable_count > 0 && selected_count == selectable_count;
        let partially_selected = selected_count > 0 && selected_count < selectable_count;
        let select_label = if all_selected {
            strings.cleanup_group_clear_selection.clone()
        } else {
            strings.cleanup_group_select_all.clone()
        };
        let busy = self.tasks.active().is_some();
        let clean_label = strings.cleanup_broken_clean_group.clone();
        h_flex()
            .id(id)
            .test_support()
            .w_full()
            .h(px(BROKEN_GROUP_HEADER_HEIGHT))
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_2)
            .px(metrics::SPACE_3)
            .bg(tokens.muted)
            .border_b_1()
            .border_color(tokens.border)
            .cursor_pointer()
            .hover(|hover| hover.bg(tokens.hover))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_broken_ref_group(kind, cx)))
            .child(
                Icon::new(if collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .with_size(metrics::ICON_SM)
                .text_color(tokens.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(metrics::FONT_SM)
                    .font_semibold()
                    .text_color(tokens.text)
                    .child(broken_kind_label(kind, strings)),
            )
            .child(pill(count.to_string(), tokens.surface, tokens.text_muted))
            .when(selectable_count > 0, |this| {
                this.child(
                    Checkbox::new(format!("{control_prefix}-select-all"))
                        .small()
                        .checked(all_selected)
                        .indeterminate(partially_selected)
                        .tooltip(select_label.clone())
                        .accessibility_label(select_label)
                        .on_click(cx.listener(move |this, checked, _, cx| {
                            cx.stop_propagation();
                            this.set_broken_ref_group_selected(kind, *checked, cx);
                        })),
                )
                .child(
                    Button::new(format!("{control_prefix}-clean"))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Trash)
                        .disabled(busy)
                        .tooltip(clean_label.clone())
                        .accessibility_label(clean_label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.clean_broken_ref_group(kind, window, cx);
                        })),
                )
            })
            .into_any_element()
    }

    fn render_broken_ref_row(
        &self,
        index: usize,
        item: &BrokenRefCandidate,
        selected: bool,
        id_prefix: &'static str,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let registry_key = regedit_key_for(item);
        let target_path = item.target_path.clone();
        let candidate = item.clone();
        let busy = self.tasks.active().is_some();
        let checkbox_label = Strings::fill(
            &strings.cleanup_broken_select_label,
            &[("target", &item.target_path)],
        );
        h_flex()
            .id(format!("{id_prefix}-item-{index}"))
            .test_support()
            .w_full()
            .h(px(BROKEN_REF_ROW_HEIGHT))
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_3)
            .px(metrics::SPACE_3)
            .py(metrics::SPACE_2)
            .border_b_1()
            .border_color(tokens.border)
            .bg(if selected {
                tokens.selection
            } else {
                tokens.surface
            })
            .when(!selected, |this| this.hover(|hover| hover.bg(tokens.hover)))
            .when(item.actionable, |this| {
                this.child(
                    Checkbox::new(format!("{id_prefix}-check-{index}"))
                        .small()
                        .checked(selected)
                        .accessibility_label(checkbox_label)
                        .on_click(cx.listener(move |this, checked, _window, cx| {
                            if *checked {
                                this.broken_ref_selection.insert(candidate.id.clone());
                            } else {
                                this.broken_ref_selection.remove(&candidate.id);
                            }
                            cx.notify();
                        })),
                )
            })
            .when(!item.actionable, |this| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(16.))
                        .flex_shrink_0()
                        .child(
                            Icon::new(IconName::Info)
                                .with_size(metrics::ICON_SM)
                                .text_color(tokens.text_muted),
                        ),
                )
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        h_flex()
                            .w_full()
                            .items_start()
                            .gap(metrics::SPACE_2)
                            .child(div().pt(px(1.)).flex_shrink_0().child(pill(
                                broken_kind_label(item.kind, strings),
                                tokens.warning_subtle,
                                tokens.warning,
                            )))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(metrics::FONT_SM)
                                    .font_medium()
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
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(metrics::SPACE_1)
                    .pl(metrics::SPACE_2)
                    .ml(metrics::SPACE_1)
                    .border_l_1()
                    .border_color(tokens.border)
                    .child(
                        Button::new(format!("{id_prefix}-copy-{index}"))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Copy)
                            .tooltip(strings.cleanup_broken_copy_path.clone())
                            .accessibility_label(strings.cleanup_broken_copy_path.clone())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    target_path.clone(),
                                ));
                            })),
                    )
                    .child(
                        Button::new(format!("{id_prefix}-open-registry-{index}"))
                            .secondary()
                            .xsmall()
                            .icon(IconName::ExternalLink)
                            .tooltip(strings.cleanup_broken_open_registry.clone())
                            .accessibility_label(strings.cleanup_broken_open_registry.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_registry_key(registry_key.clone(), cx);
                            })),
                    )
                    .when(item.actionable, |this| {
                        let candidate = item.clone();
                        this.child(
                            Button::new(format!("{id_prefix}-delete-{index}"))
                                .warning()
                                .xsmall()
                                .icon(IconName::Trash)
                                .disabled(busy)
                                .tooltip(strings.cleanup_broken_delete_item.clone())
                                .accessibility_label(strings.cleanup_broken_delete_item.clone())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_broken_ref_cleanup_confirm(
                                        vec![candidate.clone()],
                                        window,
                                        cx,
                                    );
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_runtimes_card(
        &mut self,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let motion_level = self.resolved_appearance.motion;
        let motion_spec = theme::motion_spec(motion_level);
        let now = cx.background_executor().now();
        let group_frame = self.advance_runtime_group_motion(now, motion_level, motion_spec);
        if group_frame.is_some() {
            theme::request_render_frame(window, cx.entity().entity_id());
        }
        let scanning = self.runtime_scanning();
        let busy = self.tasks.active().is_some();
        let waiting = self.snapshot.is_none();
        let scan_label = if self.runtime_advisories.is_some() {
            strings.cleanup_runtimes_rescan.clone()
        } else {
            strings.cleanup_runtimes_scan.clone()
        };
        let scan_button = action_button("cleanup-scan-runtimes", scan_label, ActionTone::Primary)
            .icon(IconName::Cpu)
            .loading(scanning)
            .disabled(busy || waiting)
            .on_click(cx.listener(|this, _, _, cx| this.start_runtime_analysis(cx)));

        let heading = cleanup_section_header(
            IconName::Cpu,
            strings.cleanup_runtimes_title.clone(),
            strings.cleanup_runtimes_hint.clone(),
            scan_button.into_any_element(),
            tokens,
        );

        let mut section = v_flex()
            .id("cleanup-runtimes-card")
            .test_support()
            .w_full()
            .h_full()
            .min_h_0()
            .child(heading);

        if scanning && self.runtime_advisories.is_some() {
            section = section.child(
                v_flex()
                    .flex_shrink_0()
                    .w_full()
                    .px(CLEANUP_SECTION_HEADER_PADDING_X)
                    .pb(metrics::SPACE_3)
                    .child(scanning_row(
                        "cleanup-runtimes-rescanning",
                        strings.cleanup_runtimes_scanning.clone(),
                        tokens,
                    )),
            );
        }

        let result = if waiting {
            result_container_fill(
                "cleanup-runtimes-result",
                tokens,
                vec![
                    div()
                        .id("cleanup-runtimes-waiting")
                        .test_support()
                        .size_full()
                        .child(state_view(
                            IconName::Cpu,
                            tokens.text_muted,
                            tokens,
                            strings.cleanup_runtimes_title.clone(),
                            strings.cleanup_runtimes_waiting.clone(),
                        ))
                        .into_any_element(),
                ],
            )
        } else if let Some(advisories) = &self.runtime_advisories {
            let referenced = advisories
                .iter()
                .filter(|advisory| advisory.status == RuntimeAdvisoryStatus::ReferencedByApps)
                .count();
            let unreferenced = advisories.len().saturating_sub(referenced);
            let summary = Strings::fill(
                &strings.cleanup_runtimes_summary,
                &[
                    ("total", &advisories.len().to_string()),
                    ("referenced", &referenced.to_string()),
                    ("unreferenced", &unreferenced.to_string()),
                ],
            );
            let mut panel_children: Vec<AnyElement> = vec![
                panel_header_band(tokens)
                    .child(
                        div()
                            .text_size(metrics::FONT_SM)
                            .font_semibold()
                            .text_color(tokens.text)
                            .child(summary),
                    )
                    .into_any_element(),
            ];
            if advisories.is_empty() {
                panel_children.push(
                    div()
                        .id("cleanup-runtimes-empty")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .size_full()
                        .child(state_view(
                            IconName::Cpu,
                            tokens.accent,
                            tokens,
                            strings.cleanup_runtimes_empty.clone(),
                            strings.cleanup_runtimes_scope_note.clone(),
                        ))
                        .into_any_element(),
                );
            } else {
                let items = advisories.clone();
                let list_rows = self.cleanup_runtime_list.rows.clone();
                let (row_sizes, row_tops) = match group_frame.as_ref() {
                    Some((range, frame)) if frame.height_scale < 0.9999 => scaled_layout(
                        &self.cleanup_runtime_list.sizes,
                        range.clone(),
                        frame.height_scale,
                    ),
                    _ => (
                        self.cleanup_runtime_list.sizes.clone(),
                        self.cleanup_runtime_list.tops.clone(),
                    ),
                };
                let list_handle = self.cleanup_runtime_scroll.clone();
                let base_handle = list_handle.base_handle().clone();
                let smooth = matches!(self.resolved_appearance.motion, EffectiveMotion::Full);
                let row_tokens = *tokens;
                let entity_id = cx.entity().entity_id();
                let pinned_overlay = pinned_row(
                    -self.cleanup_runtime_scroll.offset().y,
                    &self.cleanup_runtime_list.header_rows,
                    &row_tops,
                    &row_sizes,
                )
                .and_then(|pinned| {
                    let RuntimeListRow::Group { status, count } = *list_rows.get(pinned.row)?
                    else {
                        return None;
                    };
                    let header =
                        self.render_runtime_group_header(status, count, true, strings, tokens, cx);
                    Some(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right(SCROLLBAR_GUTTER)
                            .h(px(RUNTIME_GROUP_HEADER_HEIGHT))
                            .overflow_hidden()
                            .occlude()
                            .child(div().relative().top(pinned.slide).child(header))
                            .into_any_element(),
                    )
                });
                let entity = cx.entity();
                let row_render_sizes = row_sizes.clone();
                let group_frame_for_rows = group_frame.clone();
                let list = v_virtual_list(
                    entity,
                    "cleanup-runtimes-list",
                    row_sizes,
                    move |this, range, _window, cx| {
                        range
                            .filter_map(|index| {
                                let row = *list_rows.get(index)?;
                                let full_height = row.height();
                                let height = row_render_sizes
                                    .get(index)
                                    .map(|size| size.height)
                                    .unwrap_or(full_height);
                                let in_group = group_frame_for_rows
                                    .as_ref()
                                    .is_some_and(|(range, _)| range.contains(&index));
                                let element = match row {
                                    RuntimeListRow::Group { status, count } => this
                                        .render_runtime_group_header(
                                            status,
                                            count,
                                            false,
                                            strings,
                                            &row_tokens,
                                            cx,
                                        ),
                                    RuntimeListRow::Item { index: item_index } => {
                                        let advisory = items.get(item_index)?;
                                        this.render_runtime_row(
                                            item_index,
                                            advisory,
                                            strings,
                                            &row_tokens,
                                            cx,
                                        )
                                    }
                                };
                                if in_group {
                                    let opacity = group_frame_for_rows
                                        .as_ref()
                                        .map(|(_, frame)| frame.opacity)
                                        .unwrap_or(1.0);
                                    Some(
                                        div()
                                            .w_full()
                                            .h(height)
                                            .flex_none()
                                            .overflow_hidden()
                                            .opacity(opacity)
                                            .child(
                                                div()
                                                    .w_full()
                                                    .h(full_height)
                                                    .flex_none()
                                                    .child(element),
                                            )
                                            .into_any_element(),
                                    )
                                } else {
                                    Some(element)
                                }
                            })
                            .collect::<Vec<_>>()
                    },
                )
                .track_scroll(&list_handle)
                .size_full();
                panel_children.push(scrollable_result(
                    "cleanup-runtimes-smooth-scroll",
                    "cleanup-runtimes-scrollbar",
                    "cleanup-runtimes-list-frame",
                    base_handle,
                    list,
                    smooth,
                    Some(entity_id),
                    pinned_overlay,
                ));
            }
            panel_children.push(
                panel_footer_band(tokens)
                    .child(panel_note(
                        IconName::Info,
                        strings.cleanup_runtimes_scope_note.clone(),
                        tokens,
                    ))
                    .into_any_element(),
            );
            result_container_fill("cleanup-runtimes-result", tokens, panel_children)
        } else if scanning {
            result_container_fill(
                "cleanup-runtimes-result",
                tokens,
                vec![
                    div()
                        .id("cleanup-runtimes-scanning")
                        .test_support()
                        .size_full()
                        .child(state_view(
                            IconName::Cpu,
                            tokens.accent,
                            tokens,
                            strings.cleanup_runtimes_scanning.clone(),
                            strings.scan_progress_body.clone(),
                        ))
                        .into_any_element(),
                ],
            )
        } else {
            let idle = state_view(
                IconName::Cpu,
                tokens.accent,
                tokens,
                strings.cleanup_runtimes_idle_title.clone(),
                strings.cleanup_runtimes_idle_body.clone(),
            );
            result_container_fill(
                "cleanup-runtimes-result",
                tokens,
                vec![
                    div()
                        .id("cleanup-runtimes-idle")
                        .test_support()
                        .size_full()
                        .child(idle)
                        .into_any_element(),
                ],
            )
        };

        section = section.child(
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .px(CLEANUP_SECTION_HEADER_PADDING_X)
                .pb(metrics::SPACE_3)
                .child(result),
        );
        section.into_any_element()
    }

    fn render_runtime_group_header(
        &self,
        status: RuntimeAdvisoryStatus,
        count: usize,
        pinned: bool,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slug = runtime_status_slug(status);
        let collapsed = self.runtime_group_is_collapsed(status);
        let id = if pinned {
            format!("cleanup-runtimes-group-pinned-{slug}")
        } else {
            format!("cleanup-runtimes-group-{slug}")
        };
        let (label, color, icon) = match status {
            RuntimeAdvisoryStatus::ReferencedByApps => (
                strings.cleanup_runtimes_status_referenced.clone(),
                tokens.success,
                IconName::CircleCheck,
            ),
            RuntimeAdvisoryStatus::NoStaticReferenceFound => (
                strings.cleanup_runtimes_status_unreferenced.clone(),
                tokens.text_muted,
                IconName::Info,
            ),
        };
        h_flex()
            .id(id)
            .test_support()
            .w_full()
            .h(px(RUNTIME_GROUP_HEADER_HEIGHT))
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_2)
            .px(metrics::SPACE_3)
            .bg(tokens.muted)
            .border_b_1()
            .border_color(tokens.border)
            .cursor_pointer()
            .hover(|hover| hover.bg(tokens.hover))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_runtime_group(status, cx)))
            .child(
                Icon::new(if collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .with_size(metrics::ICON_SM)
                .text_color(tokens.text_muted),
            )
            .child(
                Icon::new(icon)
                    .with_size(metrics::ICON_SM)
                    .text_color(color),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(metrics::FONT_SM)
                    .font_semibold()
                    .text_color(tokens.text)
                    .child(label),
            )
            .child(pill(count.to_string(), tokens.surface, tokens.text_muted))
            .into_any_element()
    }

    fn render_runtime_row(
        &self,
        index: usize,
        advisory: &RuntimeAdvisory,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (status_label, status_background, status_foreground) = match advisory.status {
            RuntimeAdvisoryStatus::ReferencedByApps => (
                strings.cleanup_runtimes_status_referenced.clone(),
                tokens.success_subtle,
                tokens.success,
            ),
            RuntimeAdvisoryStatus::NoStaticReferenceFound => (
                strings.cleanup_runtimes_status_unreferenced.clone(),
                tokens.muted,
                tokens.text_muted,
            ),
        };
        let detail = match advisory.status {
            RuntimeAdvisoryStatus::ReferencedByApps => {
                if advisory.referencing_apps.is_empty() {
                    strings.cleanup_runtimes_shared_dll_ref.clone()
                } else {
                    referencing_apps_text(advisory, strings)
                }
            }
            RuntimeAdvisoryStatus::NoStaticReferenceFound => {
                strings.cleanup_runtimes_unreferenced_note.clone()
            }
        };
        let app_id = advisory.app_id.clone();
        let can_locate = self
            .snapshot
            .as_deref()
            .is_some_and(|apps| apps.iter().any(|app| app.id == advisory.app_id));

        v_flex()
            .id(format!("cleanup-runtime-item-{index}"))
            .test_support()
            .w_full()
            .h(px(RUNTIME_ROW_HEIGHT))
            .flex_none()
            .overflow_hidden()
            .gap(px(4.))
            .border_b_1()
            .border_color(tokens.border)
            .bg(tokens.surface)
            .px(metrics::SPACE_3)
            .py(metrics::SPACE_2)
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(metrics::FONT_SM)
                            .font_medium()
                            .text_color(tokens.text)
                            .line_clamp(2)
                            .child(advisory.runtime_name.clone()),
                    )
                    .child(div().pt(px(1.)).child(pill(
                        status_label,
                        status_background,
                        status_foreground,
                    )))
                    .when(can_locate, |this| {
                        this.child(
                            Button::new(format!("cleanup-locate-{index}"))
                                .secondary()
                                .xsmall()
                                .icon(IconName::Package)
                                .label(strings.cleanup_runtimes_locate.clone())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.locate_app_by_id(&app_id, window, cx);
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
                    .line_clamp(2)
                    .child(detail),
            )
            .into_any_element()
    }

    pub(crate) fn start_broken_ref_scan(&mut self, cx: &mut Context<Self>) {
        if self.tasks.active().is_some() {
            return;
        }
        let strings = self.locale.strings();
        let include_firewall = self.settings.intelligence.sweep_include_firewall_rules;
        let skip_offline = self.settings.intelligence.sweep_skip_offline_drives;
        let phase_count = if include_firewall { 5 } else { 4 };
        let start = self.tasks.start(
            strings.cleanup_broken_scan_title.clone(),
            TaskStage::BrokenRefScan(BrokenRefScanProgress {
                phase: BrokenRefScanPhase::UserPath,
                phase_index: 0,
                phase_count,
                entries_checked: 0,
                candidates_found: 0,
            }),
        );
        let id = start.id;
        let cancel = start.cancel.clone();
        let actions = self.actions.clone();
        let (sender, receiver) =
            async_channel::unbounded::<AuxScanEvent<BrokenRefScanProgress, BrokenRefSweepReport>>();
        let background = cx.background_executor().spawn(async move {
            let result = actions.scan_broken_refs(
                include_firewall,
                skip_offline,
                &cancel,
                &mut |progress| {
                    let _ = sender.send_blocking(AuxScanEvent::Progress(progress));
                },
            );
            let _ = sender.send_blocking(AuxScanEvent::Finished(result));
        });
        self._flow_task = Some(cx.spawn(async move |this, cx| {
            let _background = background;
            while let Ok(event) = receiver.recv().await {
                match event {
                    AuxScanEvent::Progress(progress) => {
                        let _ = this.update(cx, |view, cx| {
                            if view
                                .tasks
                                .apply_progress(id, TaskStage::BrokenRefScan(progress))
                            {
                                cx.notify();
                            }
                        });
                    }
                    AuxScanEvent::Finished(result) => {
                        let _ = this.update(cx, |view, cx| {
                            view.finish_broken_ref_scan(
                                id,
                                result,
                                include_firewall,
                                skip_offline,
                                cx,
                            );
                        });
                        break;
                    }
                }
            }
        }));
        cx.notify();
    }

    fn finish_broken_ref_scan(
        &mut self,
        id: u64,
        result: Result<BrokenRefSweepReport, AuxScanError>,
        include_firewall: bool,
        skip_offline: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.tasks.finish(id) {
            return;
        }
        let strings = self.locale.strings();
        match result {
            Ok(report) => {
                self.broken_ref_selection.retain(|selected| {
                    report
                        .broken
                        .iter()
                        .any(|item| item.actionable && item.id == *selected)
                });
                self.cleanup_broken_skipped_row_sizes = fixed_row_sizes(
                    report.skipped_offline_or_removable.len(),
                    BROKEN_REF_ROW_HEIGHT,
                );
                self.broken_ref_group_motion = None;
                self.broken_ref_skipped_motion = None;
                self.sweep_report = Some(Rc::new(report));
                self.rebuild_broken_ref_list();
                self.sweep_report_options = Some((include_firewall, skip_offline));
            }
            Err(AuxScanError::Cancelled) => {
                self.tasks.show_outcome(
                    TaskOutcome::new(
                        NoticeTone::Info,
                        strings.task_scan_cancelled_title.clone(),
                        strings.cleanup_broken_cancelled_body.clone(),
                    )
                    .with_retry(ScanRetry::BrokenRefs),
                );
            }
            Err(AuxScanError::Failed(detail)) => {
                let body = Strings::fill(
                    &strings.cleanup_broken_scan_failed_body,
                    &[("detail", &detail)],
                );
                self.tasks.show_outcome(
                    TaskOutcome::new(
                        NoticeTone::Warning,
                        strings.cleanup_broken_scan_failed_title.clone(),
                        body,
                    )
                    .with_retry(ScanRetry::BrokenRefs),
                );
            }
        }
        cx.notify();
    }

    pub(crate) fn request_cleanup_from_inline(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(review) = self.cleanup_leftover_review.clone() else {
            return;
        };
        self.request_leftover_cleanup_for(review.view, window, cx);
    }

    pub(crate) fn open_broken_ref_cleanup_confirm(
        &mut self,
        candidates: Vec<BrokenRefCandidate>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if candidates.is_empty() || self.tasks.active().is_some() {
            return;
        }
        self.modal = Some(crate::inventory::Modal::BrokenRefCleanupConfirm {
            candidates,
            backup: true,
        });
        self.modal_focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn set_broken_ref_backup(&mut self, backup: bool, cx: &mut Context<Self>) {
        if let Some(crate::inventory::Modal::BrokenRefCleanupConfirm {
            backup: current, ..
        }) = &mut self.modal
        {
            *current = backup;
            cx.notify();
        }
    }

    pub(crate) fn confirm_broken_ref_cleanup(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(crate::inventory::Modal::BrokenRefCleanupConfirm { candidates, backup }) =
            self.modal.take()
        else {
            return;
        };
        if candidates.is_empty() {
            return;
        }
        let strings = self.locale.strings();
        let title = if backup {
            strings.cleanup_broken_cleaning_title.clone()
        } else {
            strings.cleanup_broken_permanent_cleaning_title.clone()
        };
        let message = Strings::fill(
            if backup {
                &strings.cleanup_broken_cleaning_body
            } else {
                &strings.cleanup_broken_permanent_cleaning_body
            },
            &[("count", &candidates.len().to_string())],
        );
        self.modal = Some(crate::inventory::Modal::Busy { title, message });
        let actions = self.actions.clone();
        let action_candidates = candidates.clone();
        let background = cx
            .background_executor()
            .spawn(async move { actions.clean_broken_refs(&action_candidates, backup) });
        self._flow_task = Some(cx.spawn(async move |this, cx| {
            let result = background.await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.finish_broken_ref_cleanup(candidates, backup, result, cx);
                view.task_focus.focus(window, cx);
            });
        }));
        cx.notify();
    }

    fn finish_broken_ref_cleanup(
        &mut self,
        candidates: Vec<BrokenRefCandidate>,
        backup: bool,
        result: Result<BrokenRefCleanupOutcome, String>,
        cx: &mut Context<Self>,
    ) {
        self.modal = None;
        let strings = self.locale.strings();
        match result {
            Ok(outcome) => {
                if outcome.skipped == 0 {
                    let removed_ids: BTreeSet<&str> =
                        candidates.iter().map(|item| item.id.as_str()).collect();
                    if let Some(report) = &mut self.sweep_report {
                        let report = Rc::make_mut(report);
                        report
                            .broken
                            .retain(|item| !removed_ids.contains(item.id.as_str()));
                    }
                    self.rebuild_broken_ref_list();
                    self.broken_ref_selection
                        .retain(|id| !removed_ids.contains(id.as_str()));
                } else if outcome.removed > 0 {
                    self.sweep_report_options = None;
                    self.broken_ref_selection.clear();
                }
                let backup_id = outcome.backup_id.as_deref().unwrap_or("—");
                let body = Strings::fill(
                    if backup {
                        &strings.cleanup_broken_cleaned_body
                    } else {
                        &strings.cleanup_broken_permanent_cleaned_body
                    },
                    &[
                        ("removed", &outcome.removed.to_string()),
                        ("skipped", &outcome.skipped.to_string()),
                        ("backup", backup_id),
                    ],
                );
                self.tasks.show_outcome(crate::task::TaskOutcome::new(
                    NoticeTone::Success,
                    if backup {
                        strings.cleanup_broken_cleaned_title.clone()
                    } else {
                        strings.cleanup_broken_permanent_cleaned_title.clone()
                    },
                    body,
                ));
            }
            Err(error) => {
                let body =
                    Strings::fill(&strings.cleanup_broken_cleanup_error, &[("detail", &error)]);
                self.tasks.show_outcome(crate::task::TaskOutcome::new(
                    NoticeTone::Error,
                    strings.cleanup_broken_cleanup_failed_title.clone(),
                    body,
                ));
            }
        }
        cx.notify();
    }

    pub(crate) fn start_runtime_analysis(&mut self, cx: &mut Context<Self>) {
        if self.tasks.active().is_some() {
            return;
        }
        let Some(apps) = self.snapshot.as_deref().map(|apps| apps.to_vec()) else {
            return;
        };
        let strings = self.locale.strings();
        let total = apps.len();
        let initial = RuntimeAnalysisProgress {
            completed: 0,
            total,
            current_app: apps.first().map(|app| app.name.clone()),
            files_scanned: 0,
        };
        let start = self.tasks.start(
            strings.cleanup_runtimes_scan_title.clone(),
            TaskStage::RuntimeAnalysis(initial),
        );
        let id = start.id;
        let cancel = start.cancel.clone();
        let actions = self.actions.clone();
        let (sender, receiver) = async_channel::unbounded::<
            AuxScanEvent<RuntimeAnalysisProgress, Vec<RuntimeAdvisory>>,
        >();
        let background = cx.background_executor().spawn(async move {
            let result = actions.analyze_shared_runtimes(&apps, &cancel, &mut |progress| {
                let _ = sender.send_blocking(AuxScanEvent::Progress(progress));
            });
            let _ = sender.send_blocking(AuxScanEvent::Finished(result));
        });
        self._flow_task = Some(cx.spawn(async move |this, cx| {
            let _background = background;
            while let Ok(event) = receiver.recv().await {
                match event {
                    AuxScanEvent::Progress(progress) => {
                        let _ = this.update(cx, |view, cx| {
                            if view
                                .tasks
                                .apply_progress(id, TaskStage::RuntimeAnalysis(progress))
                            {
                                cx.notify();
                            }
                        });
                    }
                    AuxScanEvent::Finished(result) => {
                        let _ = this.update(cx, |view, cx| {
                            view.finish_runtime_analysis(id, result, cx);
                        });
                        break;
                    }
                }
            }
        }));
        cx.notify();
    }

    fn finish_runtime_analysis(
        &mut self,
        id: u64,
        result: Result<Vec<RuntimeAdvisory>, AuxScanError>,
        cx: &mut Context<Self>,
    ) {
        if !self.tasks.finish(id) {
            return;
        }
        let strings = self.locale.strings();
        match result {
            Ok(advisories) => {
                self.runtime_group_motion = None;
                self.runtime_advisories = Some(Rc::new(advisories));
                self.rebuild_runtime_list();
            }
            Err(AuxScanError::Cancelled) => {
                self.tasks.show_outcome(
                    TaskOutcome::new(
                        NoticeTone::Info,
                        strings.task_scan_cancelled_title.clone(),
                        strings.cleanup_runtimes_cancelled_body.clone(),
                    )
                    .with_retry(ScanRetry::Runtimes),
                );
            }
            Err(AuxScanError::Failed(detail)) => {
                let body = Strings::fill(
                    &strings.cleanup_runtimes_scan_failed_body,
                    &[("detail", &detail)],
                );
                self.tasks.show_outcome(
                    TaskOutcome::new(
                        NoticeTone::Warning,
                        strings.cleanup_runtimes_scan_failed_title.clone(),
                        body,
                    )
                    .with_retry(ScanRetry::Runtimes),
                );
            }
        }
        cx.notify();
    }
}

fn fixed_row_sizes(count: usize, height: f32) -> Rc<Vec<Size<Pixels>>> {
    Rc::new(
        (0..count)
            .map(|_| size(px(0.), px(height)))
            .collect::<Vec<_>>(),
    )
}

fn result_container(
    id: &'static str,
    tokens: &theme::Tokens,
    height: f32,
    children: Vec<AnyElement>,
) -> AnyElement {
    v_flex()
        .id(id)
        .test_support()
        .relative()
        .w_full()
        .h(px(height))
        .flex_none()
        .overflow_hidden()
        .rounded(metrics::RADIUS_MD)
        .border_1()
        .border_color(tokens.border)
        .bg(tokens.surface)
        .children(children)
        .into_any_element()
}

fn result_container_fill(
    id: &'static str,
    tokens: &theme::Tokens,
    children: Vec<AnyElement>,
) -> AnyElement {
    v_flex()
        .id(id)
        .test_support()
        .relative()
        .w_full()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .rounded(metrics::RADIUS_MD)
        .border_1()
        .border_color(tokens.border)
        .bg(tokens.surface)
        .children(children)
        .into_any_element()
}

fn cleanup_section_header(
    icon: IconName,
    title: String,
    hint: String,
    action: AnyElement,
    tokens: &theme::Tokens,
) -> AnyElement {
    v_flex()
        .flex_shrink_0()
        .w_full()
        .min_w_0()
        .gap(metrics::SPACE_1)
        .px(CLEANUP_SECTION_HEADER_PADDING_X)
        .pt(metrics::SPACE_2)
        .pb(metrics::SPACE_1)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap(metrics::SPACE_4)
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(metrics::SPACE_2)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(24.))
                                .flex_shrink_0()
                                .rounded(metrics::RADIUS_MD)
                                .bg(tokens.accent_subtle)
                                .child(
                                    Icon::new(icon)
                                        .with_size(metrics::ICON_SM)
                                        .text_color(tokens.accent),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(metrics::FONT_MD)
                                .font_semibold()
                                .text_color(tokens.text)
                                .truncate()
                                .child(title),
                        ),
                )
                .child(div().flex_shrink_0().child(action)),
        )
        .when(!hint.is_empty(), |this| {
            this.child(
                div()
                    .w_full()
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
                    .line_clamp(1)
                    .child(hint),
            )
        })
        .into_any_element()
}

fn panel_header_band(tokens: &theme::Tokens) -> Div {
    h_flex()
        .flex_none()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(metrics::SPACE_3)
        .px(metrics::SPACE_3)
        .py(metrics::SPACE_2)
        .bg(tokens.muted)
        .border_b_1()
        .border_color(tokens.border)
}

fn panel_footer_band(tokens: &theme::Tokens) -> Div {
    h_flex()
        .flex_none()
        .w_full()
        .items_center()
        .gap(metrics::SPACE_2)
        .px(metrics::SPACE_3)
        .py(metrics::SPACE_1)
        .border_t_1()
        .border_color(tokens.border)
        .bg(tokens.surface)
}

fn panel_note(icon: IconName, text: String, tokens: &theme::Tokens) -> Div {
    h_flex()
        .flex_1()
        .min_w_0()
        .items_start()
        .gap(metrics::SPACE_2)
        .child(
            Icon::new(icon)
                .with_size(metrics::ICON_SM)
                .flex_shrink_0()
                .text_color(tokens.text_muted),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(metrics::FONT_XS)
                .text_color(tokens.text_muted)
                .child(text),
        )
}

fn result_notice_band(
    id: &'static str,
    tone: NoticeTone,
    title: String,
    body: String,
    tokens: &theme::Tokens,
) -> AnyElement {
    let (icon, color) = notice_presentation(tone, tokens);
    h_flex()
        .id(id)
        .test_support()
        .w_full()
        .items_start()
        .gap(metrics::SPACE_2)
        .px(metrics::SPACE_3)
        .py(metrics::SPACE_2)
        .bg(tokens.muted)
        .border_b_1()
        .border_color(tokens.border)
        .child(
            Icon::new(icon)
                .with_size(metrics::ICON_SM)
                .flex_shrink_0()
                .text_color(color),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(metrics::FONT_SM)
                        .font_semibold()
                        .text_color(tokens.text)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(body),
                ),
        )
        .into_any_element()
}

fn scrollable_result(
    id: &'static str,
    scrollbar_id: &'static str,
    viewport_id: &'static str,
    handle: ScrollHandle,
    list: impl IntoElement + 'static,
    smooth: bool,
    notify_entity: Option<EntityId>,
    pinned_overlay: Option<AnyElement>,
) -> AnyElement {
    let content = div()
        .relative()
        .size_full()
        .pr(SCROLLBAR_GUTTER)
        .child(list);
    let scroll = SmoothScroll::new(id, handle.clone(), content, smooth);
    let scroll = if let Some(entity) = notify_entity {
        scroll.notify_entity(entity)
    } else {
        scroll
    };
    div()
        .id(viewport_id)
        .test_support()
        .relative()
        .flex_1()
        .w_full()
        .min_h_0()
        .overflow_hidden()
        .child(scroll)
        .when_some(pinned_overlay, |this, pinned| this.child(pinned))
        .child(vertical_scrollbar_overlay(scrollbar_id, &handle))
        .into_any_element()
}

fn scanning_row(id: &'static str, label: String, tokens: &theme::Tokens) -> AnyElement {
    h_flex()
        .id(id)
        .test_support()
        .w_full()
        .items_center()
        .gap(metrics::SPACE_2)
        .child(loading_spinner(metrics::ICON_SM, tokens.text_muted))
        .child(
            div()
                .text_size(metrics::FONT_SM)
                .text_color(tokens.text_muted)
                .child(label),
        )
        .into_any_element()
}

pub(crate) fn broken_kind_label(kind: BrokenRefKind, strings: &Strings) -> String {
    match kind {
        BrokenRefKind::UserPathEntry => strings.cleanup_broken_kind_path.clone(),
        BrokenRefKind::ShellContextVerb => strings.cleanup_broken_kind_shell.clone(),
        BrokenRefKind::UrlProtocolHandler => strings.cleanup_broken_kind_url.clone(),
        BrokenRefKind::FirewallRule => strings.cleanup_broken_kind_firewall.clone(),
    }
}

fn broken_kind_slug(kind: BrokenRefKind) -> &'static str {
    match kind {
        BrokenRefKind::UserPathEntry => "path",
        BrokenRefKind::ShellContextVerb => "shell",
        BrokenRefKind::UrlProtocolHandler => "url",
        BrokenRefKind::FirewallRule => "firewall",
    }
}

fn runtime_status_slug(status: RuntimeAdvisoryStatus) -> &'static str {
    match status {
        RuntimeAdvisoryStatus::ReferencedByApps => "referenced",
        RuntimeAdvisoryStatus::NoStaticReferenceFound => "unreferenced",
    }
}

fn regedit_key_for(candidate: &BrokenRefCandidate) -> String {
    let key_path = match candidate.kind {
        BrokenRefKind::UserPathEntry | BrokenRefKind::FirewallRule => candidate
            .source_location
            .rsplit_once('\\')
            .map(|(key, _)| key.to_string())
            .unwrap_or_else(|| candidate.source_location.clone()),
        BrokenRefKind::ShellContextVerb | BrokenRefKind::UrlProtocolHandler => {
            candidate.source_location.clone()
        }
    };
    if let Some(rest) = key_path.strip_prefix("HKCU\\") {
        format!("HKEY_CURRENT_USER\\{rest}")
    } else if let Some(rest) = key_path.strip_prefix("HKLM\\") {
        format!("HKEY_LOCAL_MACHINE\\{rest}")
    } else {
        key_path
    }
}

fn referencing_apps_text(advisory: &RuntimeAdvisory, strings: &Strings) -> String {
    let total = advisory.referencing_apps.len();
    let shown: Vec<&str> = advisory
        .referencing_apps
        .iter()
        .take(MAX_REFERENCING_APPS_SHOWN)
        .map(String::as_str)
        .collect();
    let joined = shown.join(&strings.cleanup_list_separator);
    let apps = if total > shown.len() {
        format!(
            "{joined}{}",
            Strings::fill(
                &strings.cleanup_runtimes_more,
                &[("count", &(total - shown.len()).to_string())],
            )
        )
    } else {
        joined
    };
    Strings::fill(
        &strings.cleanup_runtimes_referenced_by,
        &[("count", &total.to_string()), ("apps", &apps)],
    )
}
