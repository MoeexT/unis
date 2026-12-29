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
use unis_core::{
    BrokenRefCandidate, BrokenRefCleanupOutcome, BrokenRefKind, BrokenRefSweepReport,
    EffectiveMotion, RuntimeAdvisory, RuntimeAdvisoryStatus,
};

use crate::components::{
    ActionTone, action_button, icon_input, loading_spinner, notice_presentation, pill, state_view,
};
use crate::i18n::Strings;
use crate::inventory::{InventoryView, LeftoverRescan};
use crate::scroll_motion::{SmoothScroll, vertical_scrollbar_overlay};
use crate::task::NoticeTone;
use crate::theme::{self, metrics};

const MAX_REFERENCING_APPS_SHOWN: usize = 6;
const CLEANUP_RAIL_WIDTH: f32 = 184.;
const SKIPPED_PANEL_HEADER_HEIGHT: f32 = 36.;
const SKIPPED_PANEL_HEIGHT: f32 = 132.;
const BROKEN_REF_ROW_HEIGHT: f32 = 96.;
const RUNTIME_ROW_HEIGHT: f32 = 92.;
const CLEANUP_SECTION_HEADER_PADDING_X: Pixels = metrics::SPACE_5;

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
            .py(metrics::SPACE_3)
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
                            .text_size(metrics::FONT_XL)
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
                    .line_clamp(2)
                    .child(strings.cleanup_intro.clone()),
            );

        let rail = self.render_cleanup_rail(strings, &tokens, cx);
        let section = match self.cleanup_section {
            CleanupSection::Leftovers => self.render_scan_leftovers_card(strings, &tokens, cx),
            CleanupSection::BrokenReferences => self.render_broken_refs_card(strings, &tokens, cx),
            CleanupSection::Runtimes => self.render_runtimes_card(strings, &tokens, cx),
        };

        let spec = theme::motion_spec(theme::effective_motion(cx));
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
        let spec = theme::motion_spec(theme::effective_motion(cx));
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
        let heading = cleanup_section_header(
            IconName::ScanSearch,
            strings.scan_uninstalled.clone(),
            if inline_review.is_none() && cached {
                strings.scan_global_cached_hint.clone()
            } else {
                strings.scan_dialog_body.clone()
            },
            global_button.into_any_element(),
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
            .child(heading)
            .child(
                v_flex()
                    .flex_shrink_0()
                    .w_full()
                    .px(CLEANUP_SECTION_HEADER_PADDING_X)
                    .pb(metrics::SPACE_2)
                    .child(exact),
            );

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
                        .gap(metrics::SPACE_2)
                        .px(CLEANUP_SECTION_HEADER_PADDING_X)
                        .pb(metrics::SPACE_3)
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
                    .pb(metrics::SPACE_3)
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
                    .pb(metrics::SPACE_3)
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
        &self,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scanning = self.sweep_scanning;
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
            .disabled(scanning)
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
            self.render_broken_refs_report(report, stale, strings, tokens, cx)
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
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scanning = self.sweep_scanning;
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
                            .disabled(selected_count == 0 || scanning)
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
            let row_sizes = self.cleanup_broken_row_sizes.clone();
            let list_handle = self.cleanup_broken_scroll.clone();
            let base_handle = list_handle.base_handle().clone();
            let smooth = matches!(self.resolved_appearance.motion, EffectiveMotion::Full);
            let row_tokens = *tokens;
            let entity = cx.entity();
            let list = v_virtual_list(
                entity,
                "cleanup-broken-list",
                row_sizes,
                move |this, range, _window, cx| {
                    range
                        .filter_map(|index| {
                            let item = items.broken.get(index)?;
                            let selected = this.broken_ref_selection.contains(&item.id);
                            Some(this.render_broken_ref_row(
                                index,
                                item,
                                selected,
                                "cleanup-broken",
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
                base_handle,
                list,
                smooth,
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
            let skipped_height = (SKIPPED_PANEL_HEADER_HEIGHT
                + report.skipped_offline_or_removable.len() as f32 * BROKEN_REF_ROW_HEIGHT)
                .min(SKIPPED_PANEL_HEIGHT);
            let skipped_panel = result_container(
                "cleanup-broken-skipped-result",
                tokens,
                skipped_height,
                vec![
                    panel_header_band(tokens)
                        .child(
                            div()
                                .text_size(metrics::FONT_XS)
                                .font_semibold()
                                .text_color(tokens.text_muted)
                                .child(strings.cleanup_broken_skipped_title.clone()),
                        )
                        .into_any_element(),
                    scrollable_result(
                        "cleanup-broken-skipped-smooth-scroll",
                        "cleanup-broken-skipped-scrollbar",
                        base_handle,
                        list,
                        smooth,
                    ),
                ],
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
            .items_start()
            .gap(metrics::SPACE_2)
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
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .w_full()
                            .items_start()
                            .gap(metrics::SPACE_2)
                            .child(div().pt(px(2.)).child(pill(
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
                            .text_size(metrics::FONT_XS)
                            .text_color(tokens.text_muted)
                            .line_clamp(2)
                            .child(Strings::fill(
                                &strings.cleanup_broken_source,
                                &[("source", item.source_location.as_str())],
                            )),
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .h_full()
                    .items_center()
                    .gap(metrics::SPACE_1)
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
        &self,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scanning = self.runtime_scanning;
        let waiting = self.snapshot.is_none();
        let scan_label = if self.runtime_advisories.is_some() {
            strings.cleanup_runtimes_rescan.clone()
        } else {
            strings.cleanup_runtimes_scan.clone()
        };
        let scan_button = action_button("cleanup-scan-runtimes", scan_label, ActionTone::Primary)
            .icon(IconName::Cpu)
            .loading(scanning)
            .disabled(scanning || waiting)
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
                let row_sizes = self.cleanup_runtime_row_sizes.clone();
                let list_handle = self.cleanup_runtime_scroll.clone();
                let base_handle = list_handle.base_handle().clone();
                let smooth = matches!(self.resolved_appearance.motion, EffectiveMotion::Full);
                let row_tokens = *tokens;
                let entity = cx.entity();
                let list = v_virtual_list(
                    entity,
                    "cleanup-runtimes-list",
                    row_sizes,
                    move |this, range, _window, cx| {
                        range
                            .filter_map(|index| {
                                let advisory = items.get(index)?;
                                Some(this.render_runtime_row(
                                    index,
                                    advisory,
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
                panel_children.push(scrollable_result(
                    "cleanup-runtimes-smooth-scroll",
                    "cleanup-runtimes-scrollbar",
                    base_handle,
                    list,
                    smooth,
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

    fn start_broken_ref_scan(&mut self, cx: &mut Context<Self>) {
        if self.sweep_scanning {
            return;
        }
        self.sweep_scanning = true;
        cx.notify();
        let actions = self.actions.clone();
        let include_firewall = self.settings.intelligence.sweep_include_firewall_rules;
        let skip_offline = self.settings.intelligence.sweep_skip_offline_drives;
        let background = cx
            .background_executor()
            .spawn(async move { actions.scan_broken_refs(include_firewall, skip_offline) });
        self._sweep_task = Some(cx.spawn(async move |this, cx| {
            let report = background.await;
            let _ = this.update(cx, |view, cx| {
                view.broken_ref_selection.retain(|id| {
                    report
                        .broken
                        .iter()
                        .any(|item| item.actionable && item.id == *id)
                });
                view.cleanup_broken_row_sizes =
                    fixed_row_sizes(report.broken.len(), BROKEN_REF_ROW_HEIGHT);
                view.cleanup_broken_skipped_row_sizes = fixed_row_sizes(
                    report.skipped_offline_or_removable.len(),
                    BROKEN_REF_ROW_HEIGHT,
                );
                view.sweep_report = Some(Rc::new(report));
                view.sweep_report_options = Some((include_firewall, skip_offline));
                view.sweep_scanning = false;
                cx.notify();
            });
        }));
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
        self._sweep_task = Some(cx.spawn(async move |this, cx| {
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
                    let mut remaining = 0;
                    if let Some(report) = &mut self.sweep_report {
                        let report = Rc::make_mut(report);
                        report
                            .broken
                            .retain(|item| !removed_ids.contains(item.id.as_str()));
                        remaining = report.broken.len();
                    }
                    self.cleanup_broken_row_sizes =
                        fixed_row_sizes(remaining, BROKEN_REF_ROW_HEIGHT);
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

    fn start_runtime_analysis(&mut self, cx: &mut Context<Self>) {
        if self.runtime_scanning || self.snapshot.is_none() {
            return;
        }
        self.runtime_scanning = true;
        cx.notify();
        let actions = self.actions.clone();
        let apps: Vec<_> = self.snapshot.as_deref().unwrap_or(&[]).to_vec();
        let background = cx
            .background_executor()
            .spawn(async move { actions.analyze_shared_runtimes(&apps) });
        self._runtime_task = Some(cx.spawn(async move |this, cx| {
            let advisories = background.await;
            let _ = this.update(cx, |view, cx| {
                view.cleanup_runtime_row_sizes =
                    fixed_row_sizes(advisories.len(), RUNTIME_ROW_HEIGHT);
                view.runtime_advisories = Some(Rc::new(advisories));
                view.runtime_scanning = false;
                cx.notify();
            });
        }));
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
        .pt(metrics::SPACE_3)
        .pb(metrics::SPACE_2)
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
                                .size(px(28.))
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
        .child(
            div()
                .w_full()
                .text_size(metrics::FONT_XS)
                .text_color(tokens.text_muted)
                .line_clamp(2)
                .child(hint),
        )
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
    handle: ScrollHandle,
    list: impl IntoElement + 'static,
    smooth: bool,
) -> AnyElement {
    div()
        .relative()
        .flex_1()
        .w_full()
        .min_h_0()
        .overflow_hidden()
        .child(SmoothScroll::new(id, handle.clone(), list, smooth))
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
