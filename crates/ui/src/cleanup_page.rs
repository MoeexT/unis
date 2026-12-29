//! Cleanup page: leftover scanning, read-only broken-reference audit, and shared-runtime advisor.

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    Disableable as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use unis_core::{
    BrokenRefCandidate, BrokenRefKind, BrokenRefSweepReport, EffectiveMotion, RuntimeAdvisory,
    RuntimeAdvisoryStatus,
};

use crate::components::{ActionTone, action_button, loading_spinner, pill};
use crate::i18n::Strings;
use crate::inventory::InventoryView;
use crate::scroll_motion::{SmoothScroll, vertical_scrollbar_overlay};
use crate::theme::{self, metrics};

const MAX_REFERENCING_APPS_SHOWN: usize = 6;

impl InventoryView {
    pub(crate) fn render_cleanup_page(
        &mut self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = theme::tokens(cx);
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
                    .max_w(metrics::SETTINGS_CONTENT_WIDTH)
                    .gap(metrics::SPACE_1)
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_4)
                    .child(
                        h_flex()
                            .items_center()
                            .gap(metrics::SPACE_2)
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
                            .text_size(metrics::FONT_SM)
                            .text_color(tokens.text_muted)
                            .child(strings.cleanup_intro.clone()),
                    ),
            );

        let body = v_flex()
            .id("cleanup-content")
            .test_support()
            .w_full()
            .max_w(metrics::SETTINGS_CONTENT_WIDTH)
            .gap(metrics::SPACE_4)
            .child(self.render_scan_leftovers_card(strings, &tokens, cx))
            .child(self.render_broken_refs_card(strings, &tokens, cx))
            .child(self.render_runtimes_card(strings, &tokens, cx));

        let scroll_handle = self.cleanup_scroll.clone();
        let smooth = matches!(self.resolved_appearance.motion, EffectiveMotion::Full);
        let scroll_body = v_flex()
            .id("cleanup-scroll-body")
            .test_support()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .child(SmoothScroll::new(
                "cleanup-smooth-scroll",
                self.cleanup_scroll.clone(),
                v_flex()
                    .id("cleanup-scroll-area")
                    .test_support()
                    .size_full()
                    .track_scroll(&scroll_handle)
                    .overflow_y_scroll()
                    .items_center()
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_5)
                    .child(body),
                smooth,
            ))
            .child(
                vertical_scrollbar_overlay("cleanup-scrollbar-overlay", &scroll_handle)
                    .test_support(),
            );

        v_flex()
            .id("cleanup-page")
            .test_support()
            .size_full()
            .min_h_0()
            .bg(theme::page_background(&self.resolved_appearance, &tokens))
            .child(header)
            .child(scroll_body)
            .into_any_element()
    }

    fn render_scan_leftovers_card(
        &self,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cached = self.has_cached_global_scan();
        let busy = self.tasks.active().is_some();
        let global_label = if cached {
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
        let card = tool_card(
            IconName::ScanSearch,
            strings.scan_uninstalled.clone(),
            if cached {
                strings.scan_global_cached_hint.clone()
            } else {
                strings.scan_dialog_body.clone()
            },
            global_button.into_any_element(),
            tokens,
        )
        .id("cleanup-scan-card")
        .test_support();

        let mut exact = v_flex()
            .id("cleanup-scan-exact-section")
            .test_support()
            .w_full()
            .gap(metrics::SPACE_2)
            .child(divider(tokens))
            .child(
                v_flex()
                    .w_full()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(metrics::FONT_MD)
                            .font_semibold()
                            .text_color(tokens.text)
                            .child(strings.scan_exact_title.clone()),
                    )
                    .child(
                        div()
                            .text_size(metrics::FONT_XS)
                            .text_color(tokens.text_muted)
                            .child(strings.scan_exact_match_hint.clone()),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_end()
                    .gap(metrics::SPACE_2)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(metrics::SPACE_1)
                            .child(
                                div()
                                    .text_size(metrics::FONT_XS)
                                    .text_color(tokens.text_muted)
                                    .child(strings.scan_target_label.clone()),
                            )
                            .child(
                                div().id("scan-target-input").test_support().w_full().child(
                                    Input::new(&self.scan_target_input)
                                        .small()
                                        .aria_label(strings.scan_target_label.clone()),
                                ),
                            ),
                    )
                    .child(
                        Button::new("cleanup-scan-exact")
                            .primary()
                            .small()
                            .icon(IconName::Search)
                            .label(strings.scan_start.clone())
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
        card.child(exact).into_any_element()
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

        let mut card = tool_card(
            IconName::ScanSearch,
            strings.cleanup_broken_title.clone(),
            strings.cleanup_broken_hint.clone(),
            scan_button.into_any_element(),
            tokens,
        )
        .id("cleanup-broken-card")
        .test_support();

        card = card.child(
            v_flex()
                .w_full()
                .gap(metrics::SPACE_2)
                .rounded(metrics::RADIUS_MD)
                .bg(tokens.muted)
                .px(metrics::SPACE_3)
                .py(metrics::SPACE_2)
                .child(switch_row(
                    "cleanup-firewall",
                    strings.cleanup_broken_firewall.clone(),
                    strings.cleanup_broken_firewall_hint.clone(),
                    include_firewall,
                    scanning,
                    tokens,
                    cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.intelligence.sweep_include_firewall_rules = *checked;
                        this.sweep_report = None;
                        this.note_settings_changed(cx);
                    }),
                ))
                .child(switch_row(
                    "cleanup-skip-offline",
                    strings.cleanup_broken_skip_offline.clone(),
                    strings.cleanup_broken_skip_offline_hint.clone(),
                    skip_offline,
                    scanning,
                    tokens,
                    cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.intelligence.sweep_skip_offline_drives = *checked;
                        this.sweep_report = None;
                        this.note_settings_changed(cx);
                    }),
                )),
        );

        if let Some(report) = &self.sweep_report {
            card = card.child(self.render_broken_refs_report(report, strings, tokens, cx));
        } else if scanning {
            card = card.child(scanning_row(
                "cleanup-broken-scanning",
                strings.cleanup_broken_scanning.clone(),
                tokens,
            ));
        }
        card.into_any_element()
    }

    fn render_broken_refs_report(
        &self,
        report: &BrokenRefSweepReport,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
        let mut result = v_flex()
            .id("cleanup-sweep-result")
            .test_support()
            .w_full()
            .gap(metrics::SPACE_3)
            .child(divider(tokens))
            .child(
                div()
                    .text_size(metrics::FONT_SM)
                    .text_color(tokens.text_muted)
                    .child(summary),
            );

        if report.broken.is_empty() {
            result = result.child(
                h_flex()
                    .id("cleanup-broken-empty")
                    .test_support()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::CircleCheck)
                            .with_size(metrics::ICON_MD)
                            .text_color(tokens.success),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(metrics::FONT_SM)
                                    .font_medium()
                                    .text_color(tokens.text)
                                    .child(strings.cleanup_broken_empty_title.clone()),
                            )
                            .child(
                                div()
                                    .text_size(metrics::FONT_XS)
                                    .text_color(tokens.text_muted)
                                    .child(Strings::fill(
                                        &strings.cleanup_broken_empty_body,
                                        &[("scanned", &report.scanned_count.to_string())],
                                    )),
                            ),
                    ),
            );
        } else {
            let mut list = v_flex()
                .id("cleanup-broken-list")
                .test_support()
                .w_full()
                .gap(metrics::SPACE_2);
            for (index, item) in report.broken.iter().enumerate() {
                list = list.child(self.render_broken_ref_row(index, item, strings, tokens, cx));
            }
            result = result.child(list).child(
                h_flex()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::Info)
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
                            .child(strings.cleanup_broken_readonly_note.clone()),
                    ),
            );
        }

        if !report.skipped_offline_or_removable.is_empty() {
            let mut skipped = v_flex()
                .id("cleanup-broken-skipped")
                .test_support()
                .w_full()
                .gap(metrics::SPACE_2)
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .font_semibold()
                        .text_color(tokens.text_muted)
                        .child(strings.cleanup_broken_skipped_title.clone()),
                );
            for (index, item) in report.skipped_offline_or_removable.iter().enumerate() {
                skipped = skipped.child(
                    v_flex()
                        .id(format!("cleanup-broken-skipped-{index}"))
                        .test_support()
                        .w_full()
                        .gap(px(2.))
                        .rounded(metrics::RADIUS_MD)
                        .border_1()
                        .border_color(tokens.border)
                        .px(metrics::SPACE_3)
                        .py(metrics::SPACE_2)
                        .child(
                            h_flex()
                                .w_full()
                                .items_start()
                                .gap(metrics::SPACE_2)
                                .child(pill(
                                    broken_kind_label(item.kind, strings),
                                    tokens.muted,
                                    tokens.text_muted,
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(metrics::FONT_SM)
                                        .text_color(tokens.text_muted)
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
                );
            }
            result = result.child(skipped);
        }

        result.into_any_element()
    }

    fn render_broken_ref_row(
        &self,
        index: usize,
        item: &BrokenRefCandidate,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let registry_key = regedit_key_for(item);
        let target_path = item.target_path.clone();
        v_flex()
            .id(format!("cleanup-broken-item-{index}"))
            .test_support()
            .w_full()
            .gap(px(4.))
            .rounded(metrics::RADIUS_MD)
            .border_1()
            .border_color(tokens.border)
            .bg(tokens.muted)
            .px(metrics::SPACE_3)
            .py(metrics::SPACE_2)
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(metrics::SPACE_2)
                    .child(div().pt(px(2.)).child(pill(
                        broken_kind_label(item.kind, strings),
                        tokens.warning_subtle,
                        tokens.warning_foreground,
                    )))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(metrics::FONT_SM)
                                    .font_medium()
                                    .text_color(tokens.text)
                                    .line_clamp(2)
                                    .child(item.target_path.clone()),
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
                            .gap(metrics::SPACE_1)
                            .child(
                                Button::new(format!("cleanup-copy-{index}"))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Copy)
                                    .label(strings.cleanup_broken_copy_path.clone())
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            target_path.clone(),
                                        ));
                                    })),
                            )
                            .child(
                                Button::new(format!("cleanup-open-registry-{index}"))
                                    .secondary()
                                    .xsmall()
                                    .icon(IconName::ExternalLink)
                                    .label(strings.cleanup_broken_open_registry.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_registry_key(registry_key.clone(), cx);
                                    })),
                            ),
                    ),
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

        let mut card = tool_card(
            IconName::Cpu,
            strings.cleanup_runtimes_title.clone(),
            strings.cleanup_runtimes_hint.clone(),
            scan_button.into_any_element(),
            tokens,
        )
        .id("cleanup-runtimes-card")
        .test_support();

        if waiting {
            card = card.child(divider(tokens)).child(
                div()
                    .id("cleanup-runtimes-waiting")
                    .test_support()
                    .text_size(metrics::FONT_SM)
                    .text_color(tokens.text_muted)
                    .child(strings.cleanup_runtimes_waiting.clone()),
            );
            return card.into_any_element();
        }

        if let Some(advisories) = &self.runtime_advisories {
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
            let mut result = v_flex()
                .id("cleanup-runtimes-result")
                .test_support()
                .w_full()
                .gap(metrics::SPACE_3)
                .child(divider(tokens))
                .child(
                    div()
                        .text_size(metrics::FONT_SM)
                        .text_color(tokens.text_muted)
                        .child(summary),
                );
            if advisories.is_empty() {
                result = result.child(
                    div()
                        .id("cleanup-runtimes-empty")
                        .test_support()
                        .text_size(metrics::FONT_SM)
                        .text_color(tokens.text)
                        .child(strings.cleanup_runtimes_empty.clone()),
                );
            } else {
                let mut list = v_flex()
                    .id("cleanup-runtimes-list")
                    .test_support()
                    .w_full()
                    .gap(metrics::SPACE_2);
                for (index, advisory) in advisories.iter().enumerate() {
                    list =
                        list.child(self.render_runtime_row(index, advisory, strings, tokens, cx));
                }
                result = result.child(list).child(
                    h_flex()
                        .items_start()
                        .gap(metrics::SPACE_2)
                        .child(
                            Icon::new(IconName::Info)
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
                                .child(strings.cleanup_runtimes_scope_note.clone()),
                        ),
                );
            }
            card = card.child(result);
        } else if scanning {
            card = card.child(divider(tokens)).child(scanning_row(
                "cleanup-runtimes-scanning",
                strings.cleanup_runtimes_scanning.clone(),
                tokens,
            ));
        }
        card.into_any_element()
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
                tokens.success_foreground,
            ),
            RuntimeAdvisoryStatus::NoStaticReferenceFound => (
                strings.cleanup_runtimes_status_unreferenced.clone(),
                tokens.warning_subtle,
                tokens.warning_foreground,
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
            .gap(px(4.))
            .rounded(metrics::RADIUS_MD)
            .border_1()
            .border_color(tokens.border)
            .bg(tokens.muted)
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
                                .ghost()
                                .xsmall()
                                .icon(IconName::ArrowUpRight)
                                .label(strings.cleanup_runtimes_locate.clone())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.locate_app_by_id(&app_id, window, cx);
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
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
                view.sweep_report = Some(report);
                view.sweep_scanning = false;
                cx.notify();
            });
        }));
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
                view.runtime_advisories = Some(advisories);
                view.runtime_scanning = false;
                cx.notify();
            });
        }));
    }
}

fn tool_card(
    icon: IconName,
    title: String,
    hint: String,
    action: AnyElement,
    tokens: &theme::Tokens,
) -> Div {
    v_flex()
        .w_full()
        .rounded(metrics::RADIUS_LG)
        .border_1()
        .border_color(tokens.border)
        .bg(tokens.raised)
        .p(metrics::SPACE_4)
        .gap(metrics::SPACE_3)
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
                        .bg(tokens.accent_subtle)
                        .child(
                            Icon::new(icon)
                                .with_size(metrics::ICON_MD)
                                .text_color(tokens.accent),
                        ),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(metrics::FONT_LG)
                                .font_semibold()
                                .text_color(tokens.text)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(metrics::FONT_SM)
                                .text_color(tokens.text_muted)
                                .child(hint),
                        ),
                )
                .child(div().flex_shrink_0().child(action)),
        )
}

fn switch_row(
    id: &'static str,
    title: String,
    hint: String,
    checked: bool,
    disabled: bool,
    tokens: &theme::Tokens,
    on_toggle: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(metrics::SPACE_4)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(metrics::FONT_SM)
                        .font_medium()
                        .text_color(tokens.text)
                        .child(title.clone()),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(hint),
                ),
        )
        .child(
            Switch::new(id)
                .checked(checked)
                .disabled(disabled)
                .accessibility_label(title)
                .on_click(on_toggle)
                .into_any_element(),
        )
        .into_any_element()
}

fn divider(tokens: &theme::Tokens) -> AnyElement {
    div()
        .w_full()
        .h(metrics::DIVIDER)
        .flex_shrink_0()
        .bg(tokens.border)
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

fn broken_kind_label(kind: BrokenRefKind, strings: &Strings) -> String {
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
