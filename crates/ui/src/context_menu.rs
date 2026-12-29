//! Right-click context menus, quick filter bar, inventory export, and keyboard shortcuts modal.

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    Disableable as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    kbd::Kbd,
    v_flex,
};
use gpui_kit::*;
use unis_core::{
    AppCategory, AppSource, ExportFormat, InstalledApp, QuickFilter, UninstallMode,
    registry_key_display_path,
};

use crate::components::{ActionTone, action_button};
use crate::i18n::Strings;
use crate::inventory::{InventoryView, Modal};
use crate::task::{NoticeTone, TaskOutcome};
use crate::theme::{self, metrics};

/// Active right-click context menu state on the main workspace.
#[derive(Clone)]
pub(crate) struct AppContextMenu {
    pub(crate) app: InstalledApp,
    pub(crate) position: Point<Pixels>,
}

fn menu_item(
    id: &'static str,
    icon: IconName,
    label: String,
    danger: bool,
    tokens: &theme::Tokens,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let fg = if danger { tokens.danger } else { tokens.text };
    let icon_color = if danger {
        tokens.danger
    } else {
        tokens.text_muted
    };
    h_flex()
        .id(id)
        .test_support()
        .cursor_pointer()
        .w_full()
        .items_center()
        .gap(metrics::SPACE_2)
        .rounded(metrics::RADIUS_SM)
        .px(metrics::SPACE_3)
        .py(px(6.))
        .text_size(metrics::FONT_SM)
        .text_color(fg)
        .hover(|this| this.bg(tokens.hover))
        .on_click(on_click)
        .child(
            Icon::new(icon)
                .with_size(metrics::ICON_SM)
                .text_color(icon_color),
        )
        .child(div().flex_1().min_w_0().truncate().child(label))
        .into_any_element()
}

fn menu_divider(tokens: &theme::Tokens) -> AnyElement {
    div()
        .w_full()
        .h(metrics::DIVIDER)
        .my(metrics::SPACE_1)
        .bg(tokens.border)
        .into_any_element()
}

fn filter_chip(
    id: &'static str,
    label: String,
    active: bool,
    tokens: &theme::Tokens,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    h_flex()
        .id(id)
        .test_support()
        .cursor_pointer()
        .items_center()
        .rounded(metrics::RADIUS_SM)
        .border_1()
        .border_color(if active { tokens.accent } else { tokens.border })
        .bg(if active {
            tokens.accent_subtle
        } else {
            tokens.surface
        })
        .px(metrics::SPACE_2)
        .py(px(2.))
        .text_size(metrics::FONT_XS)
        .font_medium()
        .text_color(if active {
            tokens.accent_text
        } else {
            tokens.text_muted
        })
        .hover(|this| {
            this.bg(if active {
                tokens.accent_subtle
            } else {
                tokens.hover
            })
        })
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

/// Compute `YYYYMMDD` for 30 days prior to the current Unix timestamp (UTC-based, pure integer math).
pub(crate) fn recent_30_day_cutoff_yyyymmdd() -> u32 {
    let now_secs = unis_app::unix_now();
    let cutoff_secs = now_secs.saturating_sub(30 * 86_400);
    let days = (cutoff_secs / 86_400) as i64;
    // Civil date from Unix days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + if m <= 2 { 1 } else { 0 }).max(1970) as u32;
    year * 10_000 + (m as u32) * 100 + (d as u32)
}

fn shortcut_group(
    title: String,
    items: Vec<(&'static str, String)>,
    tokens: &theme::Tokens,
) -> AnyElement {
    let mut rows = v_flex().w_full();
    for (idx, (keys, label)) in items.into_iter().enumerate() {
        if idx > 0 {
            rows = rows.child(
                div()
                    .h(metrics::DIVIDER)
                    .mx(metrics::SPACE_4)
                    .bg(tokens.border),
            );
        }
        rows = rows.child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(metrics::SPACE_3)
                .px(metrics::SPACE_4)
                .py(metrics::SPACE_3)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(metrics::FONT_SM)
                        .text_color(tokens.text)
                        .child(label),
                )
                .child(Kbd::label(keys)),
        );
    }

    v_flex()
        .flex_1()
        .min_w_0()
        .rounded(metrics::RADIUS_LG)
        .border_1()
        .border_color(tokens.border)
        .bg(tokens.raised)
        .overflow_hidden()
        .child(
            h_flex()
                .w_full()
                .items_center()
                .border_b_1()
                .border_color(tokens.border)
                .bg(tokens.muted)
                .px(metrics::SPACE_4)
                .py(metrics::SPACE_2)
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .font_semibold()
                        .text_color(tokens.text_muted)
                        .child(title),
                ),
        )
        .child(rows)
        .into_any_element()
}

impl InventoryView {
    pub(crate) fn open_app_context_menu(
        &mut self,
        app: InstalledApp,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.modal.is_some() {
            return;
        }
        self.selected_id = Some(app.id.clone());
        self.context_menu = Some(AppContextMenu { app, position });
        cx.notify();
    }

    pub(crate) fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn set_quick_filter(&mut self, quick: QuickFilter, cx: &mut Context<Self>) {
        let next = if self.filter.quick == quick {
            QuickFilter::All
        } else {
            quick
        };
        if self.filter.quick == next {
            return;
        }
        self.filter.quick = next;
        if next == QuickFilter::Recent {
            self.filter.recent_cutoff_yyyymmdd = Some(recent_30_day_cutoff_yyyymmdd());
        }
        self.rebuild_rows(cx);
        cx.notify();
    }

    pub(crate) fn toggle_details_pane(&mut self, window: &Window, cx: &mut Context<Self>) {
        let visible = !self.settings.details_pane_visible;
        self.set_details_pane_visible(visible, window, cx);
    }

    pub(crate) fn open_shortcuts_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some() {
            return;
        }
        self.context_menu = None;
        self.modal = Some(Modal::Shortcuts);
        self.modal_focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn open_install_folder(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        let actions = self.actions.clone();
        let task = cx
            .background_executor()
            .spawn(async move { actions.reveal_in_explorer(&path) });
        cx.spawn(async move |this, cx| {
            if let Err(detail) = task.await {
                let _ = this.update(cx, |view, cx| {
                    let strings = view.locale.strings();
                    view.tasks.show_outcome(TaskOutcome::new(
                        NoticeTone::Warning,
                        strings.owner_reveal_action.clone(),
                        Strings::fill(&strings.owner_reveal_failed, &[("detail", &detail)]),
                    ));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn open_registry_key(&mut self, reg_path: String, cx: &mut Context<Self>) {
        let actions = self.actions.clone();
        let task = cx
            .background_executor()
            .spawn(async move { actions.open_registry_key(&reg_path) });
        cx.spawn(async move |this, cx| {
            if let Err(detail) = task.await {
                let _ = this.update(cx, |view, cx| {
                    let strings = view.locale.strings();
                    view.tasks.show_outcome(TaskOutcome::new(
                        NoticeTone::Warning,
                        strings.regedit_failed_title.clone(),
                        Strings::fill(&strings.regedit_failed_body, &[("detail", &detail)]),
                    ));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn export_current_inventory(
        &mut self,
        format: ExportFormat,
        cx: &mut Context<Self>,
    ) {
        let apps = self.visible_apps_snapshot(cx);
        let count = apps.len();
        let actions = self.actions.clone();
        let task = cx
            .background_executor()
            .spawn(async move { actions.export_inventory(&apps, format) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                let strings = view.locale.strings();
                let outcome = match result {
                    Ok(path) => TaskOutcome::new(
                        NoticeTone::Success,
                        strings.export_done_title.clone(),
                        Strings::fill(
                            &strings.export_done_body,
                            &[
                                ("count", &count.to_string()),
                                ("path", &path.to_string_lossy()),
                            ],
                        ),
                    ),
                    Err(detail) => TaskOutcome::new(
                        NoticeTone::Error,
                        strings.export_failed_title.clone(),
                        Strings::fill(&strings.export_failed_body, &[("detail", &detail)]),
                    ),
                };
                view.tasks.show_outcome(outcome);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn toggle_cli_path_integration(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.integration.cli_on_path = enabled;
        self.note_settings_changed(cx);
        let actions = self.actions.clone();
        let task = cx
            .background_executor()
            .spawn(async move { actions.apply_cli_path(enabled) });
        cx.spawn(async move |this, cx| {
            if let Err(detail) = task.await {
                let _ = this.update(cx, |view, cx| {
                    view.settings.integration.cli_on_path = !enabled;
                    view.note_settings_changed(cx);
                    let strings = view.locale.strings();
                    view.tasks.show_outcome(TaskOutcome::new(
                        NoticeTone::Error,
                        strings.integration_failed_title.clone(),
                        Strings::fill(&strings.integration_failed_body, &[("detail", &detail)]),
                    ));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn toggle_explorer_menu_integration(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.settings.integration.explorer_context_menu = enabled;
        self.note_settings_changed(cx);
        let actions = self.actions.clone();
        let task = cx
            .background_executor()
            .spawn(async move { actions.apply_explorer_context_menu(enabled) });
        cx.spawn(async move |this, cx| {
            if let Err(detail) = task.await {
                let _ = this.update(cx, |view, cx| {
                    view.settings.integration.explorer_context_menu = !enabled;
                    view.note_settings_changed(cx);
                    let strings = view.locale.strings();
                    view.tasks.show_outcome(TaskOutcome::new(
                        NoticeTone::Error,
                        strings.integration_failed_title.clone(),
                        Strings::fill(&strings.integration_failed_body, &[("detail", &detail)]),
                    ));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn exclude_app_from_scans(&mut self, app: &InstalledApp, cx: &mut Context<Self>) {
        if !self
            .settings
            .exclusions
            .app_ids
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&app.id))
        {
            self.settings.exclusions.app_ids.push(app.id.clone());
            self.note_settings_changed(cx);
        }
        let strings = self.locale.strings();
        self.tasks.show_outcome(TaskOutcome::new(
            NoticeTone::Info,
            strings.ctx_excluded_notice_title.clone(),
            Strings::fill(&strings.ctx_excluded_notice_body, &[("app", &app.name)]),
        ));
        cx.notify();
    }

    pub(crate) fn render_quick_filter_bar(
        &self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = theme::tokens(cx);
        let chips = [
            (
                "filter-chip-large",
                QuickFilter::Large,
                &strings.filter_large,
            ),
            (
                "filter-chip-recent",
                QuickFilter::Recent,
                &strings.filter_recent,
            ),
            ("filter-chip-msi", QuickFilter::MsiOnly, &strings.filter_msi),
            ("filter-chip-exe", QuickFilter::ExeOnly, &strings.filter_exe),
            (
                "filter-chip-user",
                QuickFilter::CurrentUser,
                &strings.filter_current_user,
            ),
            (
                "filter-chip-machine",
                QuickFilter::AllUsers,
                &strings.filter_all_users,
            ),
        ];

        let mut left = h_flex().items_center().gap(metrics::SPACE_1).min_w_0();
        for (id, quick, label) in chips {
            if self.filter.category == AppCategory::StoreApps
                && matches!(quick, QuickFilter::MsiOnly | QuickFilter::ExeOnly)
            {
                continue;
            }
            left = left.child(filter_chip(
                id,
                label.clone(),
                self.filter.quick == quick,
                &tokens,
                cx.listener(move |this, _, _, cx| {
                    this.set_quick_filter(quick, cx);
                }),
            ));
        }
        if self.filter.quick != QuickFilter::All {
            left = left.child(
                Button::new("clear-quick-filter")
                    .ghost()
                    .xsmall()
                    .label(strings.filter_clear_quick.clone())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_quick_filter(QuickFilter::All, cx);
                    })),
            );
        }

        let has_apps = self.snapshot.as_ref().is_some_and(|s| !s.is_empty());

        h_flex()
            .id("quick-filter-bar")
            .test_support()
            .h(px(34.))
            .flex_shrink_0()
            .w_full()
            .items_center()
            .justify_between()
            .gap(metrics::SPACE_2)
            .px(metrics::SPACE_4)
            .border_b_1()
            .border_color(tokens.border)
            .bg(tokens.surface)
            .child(left)
            .child(
                h_flex()
                    .items_center()
                    .gap(metrics::SPACE_1)
                    .flex_shrink_0()
                    .child(
                        Button::new("export-csv")
                            .ghost()
                            .xsmall()
                            .label(strings.export_csv.clone())
                            .disabled(!has_apps)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.export_current_inventory(ExportFormat::Csv, cx);
                            })),
                    )
                    .child(
                        Button::new("export-json")
                            .ghost()
                            .xsmall()
                            .label(strings.export_json.clone())
                            .disabled(!has_apps)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.export_current_inventory(ExportFormat::Json, cx);
                            })),
                    )
                    .child(
                        Button::new("toggle-details-pane")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Info)
                            .tooltip(strings.toggle_details_pane.clone())
                            .accessibility_label(strings.toggle_details_pane.clone())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_details_pane(window, cx);
                            })),
                    )
                    .child(
                        Button::new("open-shortcuts")
                            .ghost()
                            .xsmall()
                            .label("?")
                            .tooltip(strings.shortcuts_tooltip.clone())
                            .accessibility_label(strings.shortcuts_tooltip.clone())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_shortcuts_modal(window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn render_context_menu_overlay(
        &self,
        strings: &'static Strings,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.context_menu.as_ref()?;
        let tokens = theme::tokens(cx);
        let app = menu.app.clone();
        let is_appx = matches!(app.source, AppSource::Appx { .. });
        let has_silent = !is_appx
            && (app.quiet_uninstall_string.is_some()
                || matches!(app.source, AppSource::Msi { .. }));
        let reg_path = registry_key_display_path(&app);
        let install_folder = app.install_location.clone();
        let uninstall_cmd = app.uninstall_string.clone();
        let busy = self.tasks.active().is_some();

        let viewport = window.viewport_size();
        let menu_w = px(236.);
        let menu_h = px(280.);
        let max_x = (viewport.width - menu_w - metrics::SPACE_2).max(px(8.));
        let max_y = (viewport.height - menu_h - metrics::SPACE_2).max(px(8.));
        let left = menu.position.x.clamp(px(8.), max_x);
        let top = menu.position.y.clamp(px(8.), max_y);

        let mut list = v_flex()
            .id("app-context-menu")
            .test_support()
            .w(menu_w)
            .rounded(metrics::RADIUS_MD)
            .border_1()
            .border_color(tokens.border)
            .bg(tokens.raised)
            .shadow(theme::modal_shadow(&tokens))
            .p(metrics::SPACE_1)
            .gap(px(1.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        if !busy {
            let uninstall_app = app.clone();
            let label = if is_appx {
                strings.appx_manage_action.clone()
            } else {
                strings.ctx_uninstall.clone()
            };
            list = list.child(menu_item(
                "ctx-uninstall",
                if is_appx {
                    IconName::Settings
                } else {
                    IconName::Broom
                },
                label,
                !is_appx,
                &tokens,
                cx.listener(move |this, _, window, cx| {
                    this.context_menu = None;
                    this.open_uninstall_dialog(uninstall_app.clone(), window, cx);
                }),
            ));

            if has_silent {
                let silent_app = app.clone();
                list = list.child(menu_item(
                    "ctx-uninstall-silent",
                    IconName::Broom,
                    strings.ctx_uninstall_silent.clone(),
                    true,
                    &tokens,
                    cx.listener(move |this, _, window, cx| {
                        this.context_menu = None;
                        this.open_uninstall_dialog_with_mode(
                            silent_app.clone(),
                            UninstallMode::Silent,
                            window,
                            cx,
                        );
                    }),
                ));
            }

            let scan_name = app.name.clone();
            list = list.child(menu_item(
                "ctx-scan-leftovers",
                IconName::ScanSearch,
                strings.ctx_scan_leftovers.clone(),
                false,
                &tokens,
                cx.listener(move |this, _, window, cx| {
                    this.context_menu = None;
                    this.start_target_leftover_scan(scan_name.clone(), window, cx);
                }),
            ));
            if !is_appx {
                let batch_app = app.clone();
                list = list.child(menu_item(
                    "ctx-add-batch",
                    IconName::Package,
                    strings.ctx_add_batch.clone(),
                    false,
                    &tokens,
                    cx.listener(move |this, _, _, cx| {
                        this.context_menu = None;
                        this.enqueue_batch_uninstall(batch_app.clone(), cx);
                    }),
                ));
            }
            list = list.child(menu_divider(&tokens));
        }

        if let Some(folder) = install_folder.clone() {
            list = list.child(menu_item(
                "ctx-open-folder",
                IconName::Inspector,
                strings.ctx_open_folder.clone(),
                false,
                &tokens,
                cx.listener(move |this, _, _, cx| {
                    this.context_menu = None;
                    this.open_install_folder(folder.clone(), cx);
                }),
            ));
        }

        if let Some(key_path) = reg_path {
            list = list.child(menu_item(
                "ctx-open-regedit",
                IconName::Settings,
                strings.ctx_open_regedit.clone(),
                false,
                &tokens,
                cx.listener(move |this, _, _, cx| {
                    this.context_menu = None;
                    this.open_registry_key(key_path.clone(), cx);
                }),
            ));
        }

        list = list.child(menu_divider(&tokens));

        let copy_name = app.name.clone();
        list = list.child(menu_item(
            "ctx-copy-name",
            IconName::Info,
            strings.ctx_copy_name.clone(),
            false,
            &tokens,
            cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy_name.clone()));
                this.close_context_menu(cx);
            }),
        ));

        if let Some(folder) = install_folder {
            let folder_str = folder.to_string_lossy().into_owned();
            list = list.child(menu_item(
                "ctx-copy-location",
                IconName::Info,
                strings.ctx_copy_location.clone(),
                false,
                &tokens,
                cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(folder_str.clone()));
                    this.close_context_menu(cx);
                }),
            ));
        }

        if let Some(cmd) = uninstall_cmd {
            list = list.child(menu_item(
                "ctx-copy-uninstall-cmd",
                IconName::Info,
                strings.ctx_copy_uninstall_cmd.clone(),
                false,
                &tokens,
                cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                    this.close_context_menu(cx);
                }),
            ));
        }

        list = list.child(menu_divider(&tokens));

        let exclude_app = app.clone();
        list = list.child(menu_item(
            "ctx-exclude-app",
            IconName::TriangleAlert,
            strings.ctx_exclude_app.clone(),
            false,
            &tokens,
            cx.listener(move |this, _, _, cx| {
                this.context_menu = None;
                this.exclude_app_from_scans(&exclude_app, cx);
            }),
        ));

        Some(
            div()
                .id("context-menu-backdrop")
                .test_support()
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_context_menu(cx)),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| this.close_context_menu(cx)),
                )
                .child(div().absolute().left(left).top(top).child(list))
                .into_any_element(),
        )
    }

    pub(crate) fn render_shortcuts_modal(
        &self,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let app_items = vec![
            ("Ctrl+F", strings.shortcuts_search.clone()),
            ("Ctrl+L", strings.shortcuts_locator.clone()),
            ("Delete", strings.shortcuts_uninstall.clone()),
        ];
        let navigation_items = vec![
            ("Ctrl+1–7", strings.shortcuts_switch_tabs.clone()),
            ("Ctrl+Tab", strings.shortcuts_cycle_tabs.clone()),
            ("F1", strings.shortcuts_help.clone()),
            ("Esc", strings.shortcuts_close.clone()),
        ];

        v_flex()
            .id("shortcuts-modal")
            .test_support()
            .w_full()
            .gap(metrics::SPACE_4)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(38.))
                            .rounded(metrics::RADIUS_LG)
                            .bg(tokens.accent_subtle)
                            .child(
                                Icon::new(IconName::Keyboard)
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
                                    .text_size(metrics::FONT_XL)
                                    .font_semibold()
                                    .text_color(tokens.text)
                                    .child(strings.shortcuts_title.clone()),
                            )
                            .child(
                                div()
                                    .text_size(metrics::FONT_SM)
                                    .text_color(tokens.text_muted)
                                    .child(strings.shortcuts_subtitle.clone()),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(metrics::SPACE_4)
                    .child(shortcut_group(
                        strings.shortcuts_group_app.clone(),
                        app_items,
                        tokens,
                    ))
                    .child(shortcut_group(
                        strings.shortcuts_group_navigation.clone(),
                        navigation_items,
                        tokens,
                    )),
            )
            .child(
                h_flex().w_full().justify_end().child(
                    action_button(
                        "shortcuts-close",
                        strings.close.clone(),
                        ActionTone::Primary,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.dismiss_modal(window, cx);
                    })),
                ),
            )
            .into_any_element()
    }
}
