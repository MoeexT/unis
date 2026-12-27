//! Target Locator modal, interactive window-picker controls, external file /
//! shortcut drop overlay, and rich target inspection result views.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, TITLE_BAR_HEIGHT,
    button::{Button, ButtonVariants as _},
    clipboard::Clipboard,
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::*;
use unis_core::{OwnerObservation, OwnerWindow, OwnershipLookup, PeVersionInfo};

use crate::components::{loading_spinner, notice_panel, pill};
use crate::i18n::Strings;
use crate::inventory::InventoryView;
use crate::leftover::evidence_label;
use crate::task::NoticeTone;
use crate::theme::{self, metrics};

const MAX_DISPLAYED_WINDOWS: usize = 24;

/// Full-workspace drop overlay displayed below the title bar only while an
/// external Windows file/shortcut drag hovers over the unis window.
pub(crate) fn render_external_drop_overlay(
    task_busy: bool,
    strings: &'static Strings,
    tokens: &theme::Tokens,
    cx: &mut Context<InventoryView>,
) -> AnyElement {
    let accent = tokens.accent;
    let overlay_bg = tokens.overlay;
    let panel_bg = tokens.raised;
    let (title, body) = if task_busy {
        (
            strings.owner_drop_overlay_title.clone(),
            strings.owner_drop_busy_notice.clone(),
        )
    } else {
        (
            strings.owner_drop_overlay_title.clone(),
            strings.owner_drop_overlay_body.clone(),
        )
    };
    div()
        .id("external-drop-overlay")
        .test_support()
        .absolute()
        .top(TITLE_BAR_HEIGHT)
        .left_0()
        .right_0()
        .bottom_0()
        .flex()
        .items_center()
        .justify_center()
        .p(metrics::SPACE_6)
        .opacity(0.)
        .drag_over::<ExternalPaths>(move |style, _, _, _| style.opacity(1.).bg(overlay_bg))
        .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
            this.handle_external_drop(paths.paths(), window, cx);
        }))
        .child(
            v_flex()
                .max_w(px(460.))
                .items_center()
                .gap(metrics::SPACE_3)
                .rounded(metrics::RADIUS_LG)
                .border_2()
                .border_color(accent)
                .bg(panel_bg)
                .px(metrics::SPACE_6)
                .py(metrics::SPACE_6)
                .child(
                    Icon::new(IconName::Inspector)
                        .with_size(metrics::ICON_XL)
                        .text_color(accent),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(metrics::FONT_LG)
                        .font_semibold()
                        .text_color(tokens.text)
                        .child(title),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(metrics::FONT_SM)
                        .text_color(tokens.text_muted)
                        .child(body),
                ),
        )
        .into_any_element()
}

/// Body of the Target Locator modal: screen window picker hero card, shortcut /
/// file drop zone + path input, and searchable open-windows keyboard fallback.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_locator_lookup_body(
    input: &Entity<InputState>,
    window_filter: &Entity<InputState>,
    owner_windows: Option<&Result<Vec<OwnerWindow>, String>>,
    error: Option<&str>,
    busy: bool,
    strings: &'static Strings,
    tokens: &theme::Tokens,
    cx: &mut Context<InventoryView>,
) -> AnyElement {
    let accent = tokens.accent;
    let mut body = v_flex().w_full().gap(metrics::SPACE_3);

    // 1. Primary screen window / popup crosshair picker card.
    body = body.child(
        h_flex()
            .id("owner-pick-card")
            .test_support()
            .w_full()
            .items_center()
            .gap(metrics::SPACE_3)
            .rounded(metrics::RADIUS_MD)
            .border_1()
            .border_color(tokens.border)
            .bg(tokens.muted)
            .px(metrics::SPACE_3)
            .py(metrics::SPACE_2)
            .child(
                Icon::new(IconName::Inspector)
                    .with_size(metrics::ICON_MD)
                    .flex_shrink_0()
                    .text_color(tokens.accent),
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
                            .child(strings.owner_pick_window_action.clone()),
                    )
                    .child(
                        div()
                            .text_size(metrics::FONT_XS)
                            .text_color(tokens.text_muted)
                            .child(strings.owner_pick_window_hint.clone()),
                    ),
            )
            .child(
                Button::new("owner-pick-window")
                    .primary()
                    .small()
                    .icon(IconName::Inspector)
                    .label(strings.owner_pick_window_action.clone())
                    .tooltip(strings.owner_pick_window_tooltip.clone())
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.start_window_picker(window, cx);
                    })),
            ),
    );

    // 2. Shortcut / file drag-and-drop zone + manual path input.
    body = body.child(
        v_flex()
            .id("owner-drop-zone")
            .test_support()
            .w_full()
            .gap(metrics::SPACE_2)
            .rounded(metrics::RADIUS_MD)
            .border_1()
            .border_color(tokens.border)
            .bg(tokens.muted)
            .px(metrics::SPACE_3)
            .py(metrics::SPACE_2)
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.border_2().border_color(accent))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.handle_external_drop(paths.paths(), window, cx);
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .child(
                        Icon::new(IconName::FolderOpen)
                            .with_size(metrics::ICON_SM)
                            .text_color(tokens.accent),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(metrics::FONT_SM)
                            .font_semibold()
                            .child(strings.owner_drop_zone_title.clone()),
                    ),
            )
            .child(
                div()
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
                    .child(strings.owner_drop_zone_hint.clone()),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(metrics::SPACE_2)
                    .child(
                        div()
                            .id("owner-path-input")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .child(
                                Input::new(input)
                                    .small()
                                    .aria_label(strings.owner_path_label.clone()),
                            ),
                    )
                    .child(
                        Button::new("owner-path-submit")
                            .secondary()
                            .outline()
                            .small()
                            .icon(IconName::Search)
                            .label(strings.owner_path_action.clone())
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.submit_ownership_path(cx))),
                    ),
            ),
    );

    if busy {
        body = body.child(
            h_flex()
                .id("owner-busy")
                .test_support()
                .items_center()
                .gap(metrics::SPACE_2)
                .child(loading_spinner(metrics::ICON_SM, tokens.accent))
                .child(
                    div()
                        .text_size(metrics::FONT_SM)
                        .text_color(tokens.text_muted)
                        .child(strings.owner_busy.clone()),
                ),
        );
    }

    if let Some(error) = error {
        body = body.child(
            h_flex()
                .id("owner-lookup-error")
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

    // 3. Open windows accessible fallback list with inline filter & refresh.
    let filter_query = window_filter.read(cx).value().trim().to_lowercase();
    body = body.child(
        v_flex()
            .w_full()
            .gap(metrics::SPACE_2)
            .pt(metrics::SPACE_2)
            .border_t_1()
            .border_color(tokens.border)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .child(
                        div()
                            .text_size(metrics::FONT_SM)
                            .font_semibold()
                            .flex_shrink_0()
                            .child(strings.owner_windows_title.clone()),
                    )
                    .child(
                        div()
                            .id("owner-windows-filter")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .child(
                                Input::new(window_filter)
                                    .xsmall()
                                    .cleanable(true)
                                    .aria_label(strings.owner_window_filter_placeholder.clone()),
                            ),
                    )
                    .child(
                        Button::new("owner-windows-refresh")
                            .ghost()
                            .xsmall()
                            .icon(IconName::RefreshCw)
                            .tooltip(strings.owner_window_refresh.clone())
                            .accessibility_label(strings.owner_window_refresh.clone())
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_owner_windows(cx);
                            })),
                    ),
            ),
    );

    let windows = match owner_windows {
        None => div()
            .id("owner-windows-loading")
            .test_support()
            .text_size(metrics::FONT_SM)
            .text_color(tokens.text_muted)
            .child(strings.owner_windows_loading.clone())
            .into_any_element(),
        Some(Err(detail)) => div()
            .id("owner-windows-error")
            .test_support()
            .text_size(metrics::FONT_SM)
            .text_color(tokens.danger)
            .child(Strings::fill(
                &strings.owner_windows_error,
                &[("detail", detail)],
            ))
            .into_any_element(),
        Some(Ok(windows)) => {
            let filtered: Vec<&OwnerWindow> = windows
                .iter()
                .filter(|w| matches_window_filter(w, &filter_query))
                .take(MAX_DISPLAYED_WINDOWS)
                .collect();
            if filtered.is_empty() {
                div()
                    .id("owner-windows-empty")
                    .test_support()
                    .text_size(metrics::FONT_SM)
                    .text_color(tokens.text_muted)
                    .child(strings.owner_windows_empty.clone())
                    .into_any_element()
            } else {
                let mono_font = cx.theme().mono_font_family.clone();
                v_flex()
                    .id("owner-windows-list")
                    .test_support()
                    .w_full()
                    .gap(metrics::SPACE_1)
                    .children(filtered.into_iter().enumerate().map(|(index, window)| {
                        let window_info = window.clone();
                        let (title_part, process_part) = format_window_parts(window, strings);
                        let accessible = format_window_entry(window, strings);
                        Button::new(format!("owner-window-{index}"))
                            .secondary()
                            .small()
                            .w_full()
                            .px(metrics::SPACE_3)
                            .accessibility_label(accessible)
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.lookup_owner_window(window_info.clone(), cx);
                            }))
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .items_center()
                                    .justify_between()
                                    .gap(metrics::SPACE_3)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_left()
                                            .text_size(metrics::FONT_SM)
                                            .child(title_part),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .font_family(mono_font.clone())
                                            .text_size(metrics::FONT_XS)
                                            .text_color(tokens.text_muted)
                                            .child(process_part),
                                    ),
                            )
                    }))
                    .into_any_element()
            }
        }
    };
    body = body.child(windows);
    body.into_any_element()
}

/// Body of the Target Inspection Result modal: target identity card, system-host
/// guard, matched installed apps (Uninstall + Scan all associations), and
/// full association / orphan scan actions.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_locator_result_body(
    lookup: &OwnershipLookup,
    notice: Option<&str>,
    reveal_error: Option<&str>,
    strings: &'static Strings,
    tokens: &theme::Tokens,
    cx: &mut Context<InventoryView>,
) -> AnyElement {
    let mono_font = cx.theme().mono_font_family.clone();
    let mut body = v_flex().w_full().gap(metrics::SPACE_3);

    if let Some(notice) = notice {
        body = body.child(
            div()
                .id("owner-drop-notice")
                .test_support()
                .rounded(metrics::RADIUS_MD)
                .bg(tokens.muted)
                .px(metrics::SPACE_3)
                .py(metrics::SPACE_2)
                .text_size(metrics::FONT_XS)
                .text_color(tokens.text_muted)
                .child(notice.to_string()),
        );
    }

    if let Some(reveal_error) = reveal_error {
        body = body.child(
            div()
                .id("owner-reveal-error")
                .test_support()
                .rounded(metrics::RADIUS_MD)
                .border_1()
                .border_color(tokens.warning)
                .px(metrics::SPACE_3)
                .py(metrics::SPACE_2)
                .text_size(metrics::FONT_XS)
                .text_color(tokens.warning)
                .child(Strings::fill(
                    &strings.owner_reveal_failed,
                    &[("detail", reveal_error)],
                )),
        );
    }

    // 1. Target Identity Summary Card.
    body = body.child(render_observation_card(
        &lookup.observation,
        mono_font.clone(),
        strings,
        tokens,
        cx,
    ));

    // 2. System-host guard banner.
    if lookup.system_host {
        body = body.child(
            div()
                .id("owner-system-host-notice")
                .test_support()
                .rounded(metrics::RADIUS_MD)
                .border_1()
                .border_color(tokens.warning)
                .bg(tokens.muted)
                .px(metrics::SPACE_3)
                .py(metrics::SPACE_3)
                .child(notice_panel(
                    NoticeTone::Warning,
                    strings.owner_result_system_host_title.clone(),
                    strings.owner_result_system_host.clone(),
                    tokens,
                )),
        );
    }

    // 3. Matched Installed Applications.
    if lookup.matches.is_empty() {
        body = body.child(
            v_flex()
                .id("owner-no-matches")
                .test_support()
                .gap(metrics::SPACE_1)
                .rounded(metrics::RADIUS_MD)
                .bg(tokens.muted)
                .px(metrics::SPACE_3)
                .py(metrics::SPACE_3)
                .child(
                    div()
                        .text_size(metrics::FONT_MD)
                        .font_semibold()
                        .child(strings.owner_no_matches.clone()),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_SM)
                        .text_color(tokens.text_muted)
                        .child(strings.owner_no_matches_body.clone()),
                ),
        );
    } else {
        body = body.child(
            div()
                .text_size(metrics::FONT_SM)
                .font_semibold()
                .text_color(tokens.text_muted)
                .child(strings.owner_matches_heading.clone()),
        );
        for (index, found) in lookup.matches.iter().take(5).enumerate() {
            let evidence = evidence_label(found.evidence, strings);
            let detail = found.detail.trim().trim_matches('"');
            let evidence = Strings::fill(
                &strings.owner_match_evidence,
                &[("evidence", evidence), ("detail", detail)],
            );
            let mut meta = Vec::new();
            if let Some(version) = found.version.as_deref().filter(|value| !value.is_empty()) {
                meta.push(version.to_string());
            }
            if let Some(publisher) = found.publisher.as_deref().filter(|value| !value.is_empty()) {
                meta.push(publisher.to_string());
            }
            let meta = meta.join(" · ");
            let app_id = found.app_id.clone();
            let scan_obs = lookup.observation.clone();
            let scan_label = found.app_name.clone();

            let mut card = v_flex().gap(metrics::SPACE_1).flex_1().min_w_0().child(
                div()
                    .text_size(metrics::FONT_MD)
                    .font_semibold()
                    .child(found.app_name.clone()),
            );
            if !meta.is_empty() {
                card = card.child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(meta),
                );
            }
            card = card.child(
                div()
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
                    .child(evidence),
            );
            let mut action_row = h_flex().gap(metrics::SPACE_2).flex_shrink_0();
            if !lookup.system_host {
                action_row = action_row.child(
                    Button::new(format!("owner-match-scan-{index}"))
                        .secondary()
                        .outline()
                        .small()
                        .icon(IconName::Sparkles)
                        .label(strings.owner_scan_associations_action.clone())
                        .tooltip(strings.owner_scan_associations_tooltip.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.start_observation_scan(
                                scan_obs.clone(),
                                scan_label.clone(),
                                window,
                                cx,
                            );
                        })),
                );
            }
            let is_store_app = found.app_id.starts_with("appx:");
            let primary_label = if is_store_app {
                strings.appx_manage_action.clone()
            } else {
                strings.owner_uninstall_action.clone()
            };
            let primary_tooltip = if is_store_app {
                strings.appx_manage_tooltip.clone()
            } else {
                Strings::fill(
                    &strings.owner_uninstall_tooltip,
                    &[("app", &found.app_name)],
                )
            };
            action_row = action_row.child(
                Button::new(format!("owner-match-uninstall-{index}"))
                    .primary()
                    .small()
                    .label(primary_label)
                    .tooltip(primary_tooltip)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_owner_uninstall(&app_id, window, cx);
                    })),
            );

            body = body.child(
                h_flex()
                    .id(format!("owner-match-{index}"))
                    .test_support()
                    .w_full()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.border)
                    .bg(tokens.muted)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_3)
                    .child(card)
                    .child(action_row),
            );
        }
    }

    // 4. Full Association Scan + Orphan Scan Section (hidden for Windows system hosts).
    if !lookup.system_host {
        let obs_for_scan = lookup.observation.clone();
        let scan_label =
            observation_display_label(&lookup.observation, lookup.orphan_name.as_deref());
        let show_orphan = lookup.confident().is_none() && lookup.orphan_name.is_some();

        if show_orphan && let Some(orphan) = &lookup.orphan_name {
            let orphan_name = orphan.clone();
            let assoc_obs = obs_for_scan.clone();
            let assoc_label = scan_label.clone();
            body = body.child(
                v_flex()
                    .id("owner-orphan")
                    .test_support()
                    .w_full()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.border)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_3)
                    .child(
                        div()
                            .text_size(metrics::FONT_MD)
                            .font_semibold()
                            .child(strings.owner_orphan_heading.clone()),
                    )
                    .child(
                        div()
                            .text_size(metrics::FONT_SM)
                            .text_color(tokens.text_muted)
                            .child(Strings::fill(
                                if lookup.matches.is_empty() {
                                    &strings.owner_orphan_body
                                } else {
                                    &strings.owner_orphan_body_uncertain
                                },
                                &[("name", orphan)],
                            )),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(metrics::SPACE_2)
                            .child(
                                Button::new("owner-scan-associations")
                                    .primary()
                                    .small()
                                    .icon(IconName::Sparkles)
                                    .label(strings.owner_scan_associations_action.clone())
                                    .tooltip(strings.owner_scan_associations_tooltip.clone())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.start_observation_scan(
                                            assoc_obs.clone(),
                                            assoc_label.clone(),
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("owner-orphan-scan")
                                    .secondary()
                                    .small()
                                    .icon(IconName::Search)
                                    .label(Strings::fill(
                                        &strings.owner_orphan_action,
                                        &[("name", orphan)],
                                    ))
                                    .tooltip(Strings::fill(
                                        &strings.owner_orphan_tooltip,
                                        &[("name", orphan)],
                                    ))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.review_orphan_candidate(
                                            orphan_name.clone(),
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            );
        } else if lookup.matches.is_empty() && lookup.observation.primary_path().is_some() {
            body = body.child(
                v_flex()
                    .id("owner-associations-card")
                    .test_support()
                    .w_full()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.border)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_3)
                    .child(
                        div()
                            .text_size(metrics::FONT_MD)
                            .font_semibold()
                            .child(strings.owner_scan_associations_heading.clone()),
                    )
                    .child(
                        div()
                            .text_size(metrics::FONT_SM)
                            .text_color(tokens.text_muted)
                            .child(strings.owner_scan_associations_body.clone()),
                    )
                    .child(
                        h_flex().child(
                            Button::new("owner-scan-associations")
                                .primary()
                                .small()
                                .icon(IconName::Sparkles)
                                .label(strings.owner_scan_associations_action.clone())
                                .tooltip(strings.owner_scan_associations_tooltip.clone())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.start_observation_scan(
                                        obs_for_scan.clone(),
                                        scan_label.clone(),
                                        window,
                                        cx,
                                    );
                                })),
                        ),
                    ),
            );
        }
    }

    body.into_any_element()
}

fn render_observation_card(
    observation: &OwnerObservation,
    mono_font: SharedString,
    strings: &'static Strings,
    tokens: &theme::Tokens,
    cx: &mut Context<InventoryView>,
) -> AnyElement {
    let mut card = v_flex()
        .id("owner-result-observation")
        .test_support()
        .w_full()
        .gap(metrics::SPACE_2)
        .rounded(metrics::RADIUS_MD)
        .border_1()
        .border_color(tokens.border)
        .bg(tokens.muted)
        .px(metrics::SPACE_3)
        .py(metrics::SPACE_3);

    match observation {
        OwnerObservation::Path { path, pe_info, .. } => {
            let detail = path.to_string_lossy().to_string();
            card = card.child(copyable_path_row(
                "owner-copy-path",
                Strings::fill(&strings.owner_result_path, &[("detail", "")]),
                detail,
                mono_font.clone(),
                strings,
                tokens,
            ));
            if let Some(el) = pe_info_row(pe_info.as_ref(), strings, tokens) {
                card = card.child(el);
            }
        }
        OwnerObservation::Shortcut { shortcut, pe_info } => {
            let shortcut_text = shortcut.shortcut_path.to_string_lossy().to_string();
            card = card.child(
                div()
                    .text_size(metrics::FONT_XS)
                    .text_color(tokens.text_muted)
                    .child(Strings::fill(
                        &strings.owner_result_shortcut,
                        &[("detail", &shortcut_text)],
                    )),
            );
            match &shortcut.target_path {
                Some(target) => {
                    let target_text = target.to_string_lossy().to_string();
                    card = card.child(copyable_path_row(
                        "owner-copy-target",
                        Strings::fill(&strings.owner_result_shortcut_target, &[("detail", "")]),
                        target_text,
                        mono_font.clone(),
                        strings,
                        tokens,
                    ));
                    if !shortcut.target_exists {
                        card = card.child(div().id("owner-shortcut-missing").test_support().child(
                            pill(
                                strings.owner_result_shortcut_missing.clone(),
                                tokens.warning_subtle,
                                tokens.warning,
                            ),
                        ));
                    }
                }
                None => {
                    card = card.child(div().id("owner-shortcut-missing").test_support().child(
                        pill(
                            strings.owner_result_shortcut_unresolved.clone(),
                            tokens.warning_subtle,
                            tokens.warning,
                        ),
                    ));
                }
            }
            if let Some(args) = &shortcut.arguments {
                card = card.child(
                    div()
                        .font_family(mono_font.clone())
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(Strings::fill(
                            &strings.owner_result_shortcut_args,
                            &[("detail", args)],
                        )),
                );
            }
            if let Some(wd) = &shortcut.working_dir {
                let wd_text = wd.to_string_lossy().to_string();
                card = card.child(
                    div()
                        .font_family(mono_font.clone())
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(Strings::fill(
                            &strings.owner_result_shortcut_workdir,
                            &[("detail", &wd_text)],
                        )),
                );
            }
            if let Some(el) = pe_info_row(pe_info.as_ref(), strings, tokens) {
                card = card.child(el);
            }
        }
        OwnerObservation::Window {
            title,
            process_id,
            executable,
            class_name,
            pe_info,
            parent_process,
            access_limited,
        } => {
            let title_label = if title.is_empty() {
                strings.owner_window_untitled.as_str()
            } else {
                title.as_str()
            };
            card =
                card.child(
                    h_flex()
                        .items_center()
                        .gap(metrics::SPACE_2)
                        .flex_wrap()
                        .child(div().text_size(metrics::FONT_MD).font_semibold().child(
                            Strings::fill(&strings.owner_result_window, &[("detail", title_label)]),
                        ))
                        .child(pill(
                            format!("PID {process_id}"),
                            tokens.badge,
                            tokens.text_muted,
                        )),
                );
            if let Some(class) = class_name {
                card = card.child(
                    div()
                        .font_family(mono_font.clone())
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(Strings::fill(
                            &strings.owner_result_class,
                            &[("detail", class)],
                        )),
                );
            }
            if let Some(exe) = executable {
                let exe_text = exe.to_string_lossy().to_string();
                card = card.child(copyable_path_row(
                    "owner-copy-exe",
                    Strings::fill(&strings.owner_result_executable, &[("detail", "")]),
                    exe_text,
                    mono_font.clone(),
                    strings,
                    tokens,
                ));
            } else if *access_limited {
                card = card.child(
                    div()
                        .id("owner-access-limited")
                        .test_support()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.warning)
                        .child(Strings::fill(
                            &strings.owner_result_access_limited,
                            &[("pid", &process_id.to_string())],
                        )),
                );
            } else {
                let proc_text = format!("PID {process_id}");
                card = card.child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(Strings::fill(
                            &strings.owner_result_process,
                            &[("detail", &proc_text)],
                        )),
                );
            }
            if let Some(parent) = parent_process {
                let parent_label = match &parent.executable {
                    Some(exe) => format!(
                        "{} (PID {})",
                        exe.file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| exe.to_string_lossy().to_string()),
                        parent.process_id
                    ),
                    None => format!("PID {}", parent.process_id),
                };
                card = card.child(
                    div()
                        .id("owner-parent-process")
                        .test_support()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(Strings::fill(
                            &strings.owner_result_parent,
                            &[("detail", &parent_label)],
                        )),
                );
            }
            if let Some(el) = pe_info_row(pe_info.as_ref(), strings, tokens) {
                card = card.child(el);
            }
        }
    }

    if let Some(reveal_path) = observation.reveal_path() {
        let reveal_target: PathBuf = reveal_path.to_path_buf();
        card = card.child(
            h_flex().pt(metrics::SPACE_1).child(
                Button::new("owner-reveal-location")
                    .secondary()
                    .outline()
                    .xsmall()
                    .icon(IconName::FolderOpen)
                    .label(strings.owner_reveal_action.clone())
                    .tooltip(strings.owner_reveal_tooltip.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.reveal_owner_path(reveal_target.clone(), cx);
                    })),
            ),
        );
    }

    card.into_any_element()
}

fn copyable_path_row(
    copy_id: &'static str,
    prefix: String,
    value: String,
    mono_font: SharedString,
    strings: &'static Strings,
    tokens: &theme::Tokens,
) -> AnyElement {
    h_flex()
        .w_full()
        .items_start()
        .gap(metrics::SPACE_2)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(prefix),
                )
                .child(
                    div()
                        .font_family(mono_font)
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text)
                        .child(value.clone()),
                ),
        )
        .child(
            Clipboard::new(copy_id)
                .value(value)
                .tooltip(strings.copy_value.clone())
                .accessibility_label(strings.copy_value.clone()),
        )
        .into_any_element()
}

fn pe_info_row(
    pe: Option<&PeVersionInfo>,
    strings: &'static Strings,
    tokens: &theme::Tokens,
) -> Option<AnyElement> {
    let pe = pe?;
    let mut parts = Vec::new();
    if let Some(product) = &pe.product_name {
        parts.push(product.as_str());
    }
    if let Some(company) = &pe.company_name
        && !parts.iter().any(|p| p.eq_ignore_ascii_case(company))
    {
        parts.push(company.as_str());
    }
    if let Some(desc) = &pe.file_description
        && parts.is_empty()
    {
        parts.push(desc.as_str());
    }
    if parts.is_empty() {
        return None;
    }
    let detail = parts.join(" · ");
    Some(
        div()
            .id("owner-pe-info")
            .test_support()
            .text_size(metrics::FONT_XS)
            .text_color(tokens.text_muted)
            .child(Strings::fill(
                &strings.owner_result_product,
                &[("detail", &detail)],
            ))
            .into_any_element(),
    )
}

fn format_window_parts(window: &OwnerWindow, strings: &Strings) -> (String, String) {
    let process = window
        .executable
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| format!("PID {}", window.process_id));
    let title = if window.title.is_empty() {
        match window.class_name.as_deref() {
            Some(class) => format!("{} [{class}]", strings.owner_window_untitled),
            None => strings.owner_window_untitled.clone(),
        }
    } else {
        window.title.clone()
    };
    (title, process)
}

pub(crate) fn format_window_entry(window: &OwnerWindow, strings: &Strings) -> String {
    let (title, process) = format_window_parts(window, strings);
    Strings::fill(
        &strings.owner_window_item,
        &[("title", &title), ("process", &process)],
    )
}

pub(crate) fn matches_window_filter(window: &OwnerWindow, query_lower: &str) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    if window.title.to_lowercase().contains(query_lower) {
        return true;
    }
    if window
        .class_name
        .as_deref()
        .is_some_and(|c| c.to_lowercase().contains(query_lower))
    {
        return true;
    }
    if window
        .executable
        .as_deref()
        .is_some_and(|p| p.to_string_lossy().to_lowercase().contains(query_lower))
    {
        return true;
    }
    window.process_id.to_string().contains(query_lower)
}

pub(crate) fn observation_display_label(
    observation: &OwnerObservation,
    orphan_name: Option<&str>,
) -> String {
    if let Some(name) = orphan_name.filter(|s| !s.trim().is_empty()) {
        return name.to_string();
    }
    if let Some(product) = observation
        .pe_info()
        .and_then(|pe| pe.product_name.as_deref())
        .filter(|s| !s.trim().is_empty())
    {
        return product.to_string();
    }
    if let Some(path) = observation.primary_path()
        && let Some(stem) = path
            .file_stem()
            .or_else(|| path.file_name())
            .and_then(|s| s.to_str())
    {
        return stem.to_string();
    }
    match observation {
        OwnerObservation::Window {
            title, process_id, ..
        } => {
            if !title.trim().is_empty() {
                title.clone()
            } else {
                format!("PID {process_id}")
            }
        }
        OwnerObservation::Path { path, .. } => Path::new(path).to_string_lossy().to_string(),
        OwnerObservation::Shortcut { shortcut, .. } => shortcut
            .shortcut_path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "Shortcut".to_string()),
    }
}
