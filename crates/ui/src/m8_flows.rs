//! M8 interactive UI workflows: batch uninstall queue, re-appearance banner,
//! details intelligence (Authenticode, broken entry, Modify/Repair, footprint breakdown,
//! install cohorts), in-app AppX removal, guided force removal, and permission-denied view.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    Disableable as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use unis_core::{
    AppEnrichment, AppSource, AuthenticodeStatus, ForceRemovalPlan, HistoryKind, InstalledApp,
    PermissionDeniedRecovery, RiskTier, UninstallMode, detect_install_cohorts,
    detect_reappeared_apps,
};

use crate::components::{ActionTone, action_button, notice_panel, pill, state_view};
use crate::format::format_size_bytes;
use crate::i18n::Strings;
use crate::inventory::{InventoryView, Modal};
use crate::leftover::target_label;
use crate::task::{NoticeTone, TaskOutcome, TaskStage};
use crate::theme::{self, metrics};

impl InventoryView {
    /// Recompute zero-daemon re-appearance alerts and install cohorts in memory after load.
    pub(crate) fn recompute_intelligence_caches(&mut self) {
        let Some(apps) = self.snapshot.as_deref() else {
            self.reappeared_apps.clear();
            self.install_cohorts.clear();
            return;
        };
        if self.settings.intelligence.reappearance_alerts {
            self.reappeared_apps = detect_reappeared_apps(
                apps,
                &self.history.history,
                &self.settings.intelligence.dismissed_reappearances,
            );
        } else {
            self.reappeared_apps.clear();
        }
        if self.settings.intelligence.install_cohort_hints {
            self.install_cohorts = detect_install_cohorts(apps);
        } else {
            self.install_cohorts.clear();
        }
    }

    /// Lazily load read-only `AppEnrichment` for the selected app off the UI thread.
    pub(crate) fn ensure_app_enrichment(&mut self, app: &InstalledApp, cx: &mut Context<Self>) {
        if self.enrichment_cache.contains_key(&app.id)
            || self.enrichment_in_flight.as_deref() == Some(app.id.as_str())
        {
            return;
        }
        let app = app.clone();
        let app_id = app.id.clone();
        self.enrichment_in_flight = Some(app_id.clone());
        let actions = self.actions.clone();
        let compute_footprint = self.settings.intelligence.background_disk_sizing;
        let task = cx.background_executor().spawn(async move {
            let cancel = AtomicBool::new(false);
            actions.enrich_app(&app, compute_footprint, &cancel)
        });
        self._enrichment_task = Some(cx.spawn(async move |this, cx| {
            let enrichment = task.await;
            let _ = this.update(cx, |view, cx| {
                if view.enrichment_in_flight.as_deref() == Some(app_id.as_str()) {
                    view.enrichment_in_flight = None;
                }
                view.enrichment_cache.insert(app_id, enrichment);
                cx.notify();
            });
        }));
    }

    pub(crate) fn dismiss_reappeared_app(&mut self, app_id: String, cx: &mut Context<Self>) {
        if !self
            .settings
            .intelligence
            .dismissed_reappearances
            .iter()
            .any(|id| id.eq_ignore_ascii_case(&app_id))
        {
            self.settings
                .intelligence
                .dismissed_reappearances
                .push(app_id);
            self.note_settings_changed(cx);
        }
        self.recompute_intelligence_caches();
        cx.notify();
    }

    pub(crate) fn enqueue_batch_uninstall(&mut self, app: InstalledApp, cx: &mut Context<Self>) {
        if matches!(app.source, AppSource::Appx { .. }) {
            return;
        }
        if !self.batch_queue.iter().any(|queued| queued.id == app.id) {
            self.batch_queue.push(app);
            cx.notify();
        }
    }

    pub(crate) fn clear_batch_queue(&mut self, cx: &mut Context<Self>) {
        if !self.batch_queue.is_empty() {
            self.batch_queue.clear();
            cx.notify();
        }
    }

    pub(crate) fn start_batch_uninstall(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tasks.active().is_some() || self.batch_queue.is_empty() {
            return;
        }
        let queued = std::mem::take(&mut self.batch_queue);
        let total = queued.len();
        let first_name = queued[0].name.clone();
        let strings = self.locale.strings();
        let start = self.tasks.start(
            Strings::fill(
                &strings.batch_queue_summary,
                &[("count", &total.to_string())],
            ),
            TaskStage::BatchUninstall {
                current_index: 0,
                total,
                current_app: first_name,
            },
        );
        let task_id = start.id;
        let cancel = start.cancel.clone();
        let actions = self.actions.clone();
        let timeout_secs = u64::from(self.settings.uninstall_timeout_secs);
        enum BatchEvent {
            Progress(usize, String),
            Finished(Vec<(InstalledApp, unis_core::UninstallReceipt)>),
        }
        let (tx, rx) = async_channel::unbounded::<BatchEvent>();

        let background = cx.background_executor().spawn(async move {
            let mut receipts = Vec::new();
            for (index, app) in queued.iter().enumerate() {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                let _ = tx.send_blocking(BatchEvent::Progress(index, app.name.clone()));
                let mode = if app.quiet_uninstall_string.is_some()
                    || matches!(app.source, AppSource::Msi { .. })
                {
                    UninstallMode::Silent
                } else {
                    UninstallMode::Interactive
                };
                if let Ok(plan) = actions.plan_uninstall(app, mode)
                    && let Ok(result) = actions.execute_uninstall_with_timeout(
                        &plan,
                        timeout_secs,
                        &cancel,
                        &mut |_| {},
                    )
                {
                    let receipt = actions.verify_uninstall(app, &result);
                    receipts.push((app.clone(), receipt));
                }
            }
            let _ = tx.send_blocking(BatchEvent::Finished(receipts));
        });

        self._flow_task = Some(cx.spawn(async move |this, cx| {
            let _background = background;
            while let Ok(event) = rx.recv().await {
                match event {
                    BatchEvent::Progress(index, name) => {
                        let _ = this.update(cx, |view, cx| {
                            view.tasks.apply_progress(
                                task_id,
                                TaskStage::BatchUninstall {
                                    current_index: index,
                                    total,
                                    current_app: name,
                                },
                            );
                            cx.notify();
                        });
                    }
                    BatchEvent::Finished(receipts) => {
                        let _ = this.update(cx, |view, cx| {
                            if !view.tasks.finish(task_id) {
                                return;
                            }
                            let completed = receipts.len();
                            for (app, receipt) in receipts {
                                view.record_history(
                                    HistoryKind::Uninstall {
                                        app_id: app.id,
                                        app_name: app.name,
                                        receipt: Some(receipt),
                                        error: None,
                                        rechecked_at: None,
                                    },
                                    cx,
                                );
                            }
                            view.clear_leftover_cache();
                            view.reload(cx);
                            let strings = view.locale.strings();
                            view.tasks.show_outcome(TaskOutcome::new(
                                NoticeTone::Success,
                                strings.batch_queue_done_title.clone(),
                                Strings::fill(
                                    &strings.batch_queue_done_body,
                                    &[
                                        ("completed", &completed.to_string()),
                                        ("total", &total.to_string()),
                                    ],
                                ),
                            ));
                            cx.notify();
                        });
                        break;
                    }
                }
            }
        }));
        self.task_focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn open_appx_remove_confirm(
        &mut self,
        app: InstalledApp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tasks.active().is_some() {
            return;
        }
        let AppSource::Appx { full_name, .. } = &app.source else {
            return;
        };
        self.modal = Some(Modal::AppxRemoveConfirm {
            full_name: full_name.clone(),
            is_system: app.system_component,
            app: Box::new(app),
        });
        self.modal_focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn confirm_appx_remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::AppxRemoveConfirm { app, full_name, .. }) = self.modal.take() else {
            return;
        };
        let strings = self.locale.strings();
        let title = Strings::fill(&strings.appx_remove_running_title, &[("app", &app.name)]);
        let start = self.tasks.start(
            title,
            TaskStage::AppxRemove {
                app_name: app.name.clone(),
                full_name: full_name.clone(),
            },
        );
        let task_id = start.id;
        let actions = self.actions.clone();
        let policy = self.settings.high_risk;
        let task_full_name = full_name.clone();
        let background = cx
            .background_executor()
            .spawn(async move { actions.remove_appx_package(&task_full_name, &policy) });
        self._flow_task = Some(cx.spawn(async move |this, cx| {
            let result = background.await;
            let _ = this.update(cx, |view, cx| {
                if !view.tasks.finish(task_id) {
                    return;
                }
                let strings = view.locale.strings();
                match result {
                    Ok(receipt) => {
                        view.reload(cx);
                        let state_str = format!("{:?}", receipt.verification.state);
                        view.record_history(
                            HistoryKind::Uninstall {
                                app_id: app.id.clone(),
                                app_name: app.name.clone(),
                                receipt: Some(receipt.clone()),
                                error: None,
                                rechecked_at: None,
                            },
                            cx,
                        );
                        view.tasks.show_outcome(
                            TaskOutcome::new(
                                NoticeTone::Success,
                                strings.appx_remove_done_title.clone(),
                                Strings::fill(
                                    &strings.appx_remove_done_body,
                                    &[("app", &app.name), ("state", &state_str)],
                                ),
                            )
                            .with_receipt(receipt),
                        );
                    }
                    Err(detail) => {
                        if detail.to_ascii_lowercase().contains("denied")
                            || detail.to_ascii_lowercase().contains("rejected")
                        {
                            view.modal = Some(Modal::PermissionDenied {
                                recovery: PermissionDeniedRecovery {
                                    operation: format!("Remove {}", app.name),
                                    target: Some(full_name),
                                    win32_code: None,
                                    can_retry_elevated: false,
                                    recommend_windows_settings: true,
                                },
                            });
                        } else {
                            view.tasks.show_outcome(TaskOutcome::new(
                                NoticeTone::Error,
                                strings.appx_remove_failed_title.clone(),
                                detail,
                            ));
                        }
                    }
                }
                cx.notify();
            });
        }));
        self.task_focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn open_force_removal_confirm(
        &mut self,
        app: InstalledApp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tasks.active().is_some() {
            return;
        }
        let plan = self
            .actions
            .plan_force_removal(&app, &self.settings.high_risk);
        self.modal = Some(Modal::ForceRemovalConfirm {
            app: Box::new(app),
            plan: Box::new(plan),
        });
        self.modal_focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn launch_app_modify(&mut self, modify_path: String, cx: &mut Context<Self>) {
        let actions = self.actions.clone();
        let task = cx
            .background_executor()
            .spawn(async move { actions.launch_modify(&modify_path) });
        cx.spawn(async move |this, cx| {
            if let Err(detail) = task.await {
                let _ = this.update(cx, |view, cx| {
                    let strings = view.locale.strings();
                    view.tasks.show_outcome(TaskOutcome::new(
                        NoticeTone::Warning,
                        strings.details_modify_action.clone(),
                        detail,
                    ));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn render_reappearance_banner(
        &self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let first = self.reappeared_apps.first()?;
        let tokens = theme::tokens(cx);
        let dismiss_id = first.app_id.clone();
        let body = Strings::fill(
            &strings.reappearance_banner_body,
            &[("app", &first.app_name)],
        );
        Some(
            h_flex()
                .id("reappearance-banner")
                .test_support()
                .flex_shrink_0()
                .w_full()
                .items_center()
                .justify_between()
                .gap(metrics::SPACE_3)
                .px(metrics::SPACE_4)
                .py(metrics::SPACE_2)
                .border_b_1()
                .border_color(tokens.warning)
                .bg(tokens.warning_subtle)
                .child(
                    h_flex()
                        .items_center()
                        .gap(metrics::SPACE_2)
                        .flex_1()
                        .min_w_0()
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .with_size(metrics::ICON_SM)
                                .text_color(tokens.warning),
                        )
                        .child(
                            div()
                                .text_size(metrics::FONT_XS)
                                .font_semibold()
                                .text_color(tokens.text)
                                .child(strings.reappearance_banner_title.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(metrics::FONT_XS)
                                .text_color(tokens.text_muted)
                                .child(body),
                        ),
                )
                .child(
                    Button::new("reappearance-dismiss-0")
                        .ghost()
                        .xsmall()
                        .label(strings.reappearance_dismiss.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.dismiss_reappeared_app(dismiss_id.clone(), cx);
                        })),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn render_batch_queue_bar(
        &self,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.batch_queue.is_empty() {
            return None;
        }
        let tokens = theme::tokens(cx);
        let summary = Strings::fill(
            &strings.batch_queue_summary,
            &[("count", &self.batch_queue.len().to_string())],
        );
        Some(
            h_flex()
                .id("batch-queue-bar")
                .test_support()
                .flex_shrink_0()
                .w_full()
                .items_center()
                .justify_between()
                .gap(metrics::SPACE_3)
                .px(metrics::SPACE_4)
                .py(metrics::SPACE_2)
                .border_b_1()
                .border_color(tokens.border)
                .bg(tokens.accent_subtle)
                .child(
                    div()
                        .text_size(metrics::FONT_SM)
                        .font_semibold()
                        .text_color(tokens.accent_text)
                        .child(summary),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(metrics::SPACE_2)
                        .child(
                            Button::new("batch-clear")
                                .ghost()
                                .xsmall()
                                .label(strings.batch_queue_clear.clone())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_batch_queue(cx);
                                })),
                        )
                        .child(
                            action_button(
                                "batch-start",
                                strings.batch_queue_start.clone(),
                                ActionTone::Warning,
                            )
                            .disabled(self.tasks.active().is_some())
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.start_batch_uninstall(window, cx);
                                },
                            )),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn render_details_intelligence(
        &self,
        app: &InstalledApp,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let enrichment: Option<&AppEnrichment> = self.enrichment_cache.get(&app.id);
        let cohort = self.install_cohorts.get(&app.id);
        let mut block = v_flex().w_full().gap(metrics::SPACE_2);
        let mut any = false;

        if let Some(enr) = enrichment {
            // Authenticode badge
            let sig_pill = match enr.signature_status {
                AuthenticodeStatus::SignedValid => Some(pill(
                    strings.sig_valid.clone(),
                    tokens.success_subtle,
                    tokens.success,
                )),
                AuthenticodeStatus::SignedUntrusted => Some(pill(
                    strings.sig_untrusted.clone(),
                    tokens.warning_subtle,
                    tokens.warning,
                )),
                AuthenticodeStatus::Unsigned => Some(pill(
                    strings.sig_unsigned.clone(),
                    tokens.muted,
                    tokens.text_muted,
                )),
                AuthenticodeStatus::Unknown => None,
            };
            if let Some(badge) = sig_pill {
                any = true;
                block = block.child(h_flex().gap(metrics::SPACE_2).child(badge));
            }

            // Broken entry warning + Force Remove button
            if enr.broken.is_some() {
                any = true;
                let force_app = app.clone();
                block = block.child(
                    v_flex()
                        .id("details-broken-notice")
                        .test_support()
                        .w_full()
                        .gap(metrics::SPACE_2)
                        .rounded(metrics::RADIUS_MD)
                        .border_1()
                        .border_color(tokens.warning)
                        .bg(tokens.warning_subtle)
                        .p(metrics::SPACE_2)
                        .child(
                            div()
                                .text_size(metrics::FONT_XS)
                                .text_color(tokens.text)
                                .child(strings.details_broken_banner.clone()),
                        )
                        .child(
                            Button::new("details-force-remove")
                                .secondary()
                                .xsmall()
                                .label(strings.details_force_remove.clone())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_force_removal_confirm(force_app.clone(), window, cx);
                                })),
                        ),
                );
            }

            // Inferred silent hint (opt-in)
            if self.settings.intelligence.silent_switch_hints
                && let Some(hint) = &enr.silent_hint
            {
                any = true;
                let label = Strings::fill(
                    &strings.details_silent_hint,
                    &[
                        ("engine", hint.engine.display_name()),
                        ("args", &hint.args_preview()),
                    ],
                );
                block = block.child(
                    div()
                        .id("details-silent-hint")
                        .test_support()
                        .rounded(metrics::RADIUS_SM)
                        .bg(tokens.accent_subtle)
                        .px(metrics::SPACE_2)
                        .py(px(4.))
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.accent_text)
                        .child(label),
                );
            }

            // Modify / Repair button
            if !enr.no_modify
                && let Some(modify) = enr.modify_path.clone()
            {
                any = true;
                block = block.child(
                    Button::new("details-modify-app")
                        .secondary()
                        .xsmall()
                        .label(strings.details_modify_action.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.launch_app_modify(modify.clone(), cx);
                        })),
                );
            }

            // True disk footprint breakdown
            if self.settings.intelligence.background_disk_sizing
                && let Some(fp) = &enr.footprint
                && fp.total_bytes() > 0
            {
                any = true;
                block = block.child(
                    v_flex()
                        .id("details-footprint")
                        .test_support()
                        .w_full()
                        .gap(px(3.))
                        .rounded(metrics::RADIUS_MD)
                        .border_1()
                        .border_color(tokens.border)
                        .bg(tokens.muted)
                        .p(metrics::SPACE_2)
                        .child(
                            div()
                                .text_size(metrics::FONT_XS)
                                .font_semibold()
                                .text_color(tokens.text)
                                .child(strings.details_footprint_title.clone()),
                        )
                        .child(footprint_line(
                            &strings.details_footprint_program,
                            fp.program_bytes,
                            tokens,
                        ))
                        .child(footprint_line(
                            &strings.details_footprint_userdata,
                            fp.user_data_bytes,
                            tokens,
                        ))
                        .child(footprint_line(
                            &strings.details_footprint_cache,
                            fp.cache_and_logs_bytes,
                            tokens,
                        )),
                );
            }
        }

        // Install-cohort companion hints
        if let Some(hint) = cohort
            && let Some(snapshot) = self.snapshot.as_deref()
        {
            let companions: Vec<InstalledApp> = hint
                .related_app_ids
                .iter()
                .filter_map(|id| snapshot.iter().find(|a| a.id == *id).cloned())
                .take(4)
                .collect();
            if !companions.is_empty() {
                any = true;
                let mut cohort_card = v_flex()
                    .id("details-cohort")
                    .test_support()
                    .w_full()
                    .gap(metrics::SPACE_1)
                    .rounded(metrics::RADIUS_MD)
                    .border_1()
                    .border_color(tokens.border)
                    .bg(tokens.muted)
                    .p(metrics::SPACE_2)
                    .child(
                        div()
                            .text_size(metrics::FONT_XS)
                            .font_semibold()
                            .text_color(tokens.text)
                            .child(strings.details_cohort_title.clone()),
                    );
                for (idx, companion) in companions.into_iter().enumerate() {
                    let name = companion.name.clone();
                    cohort_card = cohort_card.child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(metrics::SPACE_2)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(metrics::FONT_XS)
                                    .text_color(tokens.text_muted)
                                    .child(name),
                            )
                            .child(
                                Button::new(format!("cohort-queue-{idx}"))
                                    .ghost()
                                    .xsmall()
                                    .label(strings.details_cohort_queue.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.enqueue_batch_uninstall(companion.clone(), cx);
                                    })),
                            ),
                    );
                }
                block = block.child(cohort_card);
            }
        }

        if !matches!(app.source, AppSource::Appx { .. }) {
            any = true;
            let slim_app = app.clone();
            block = block.child(
                h_flex().gap(metrics::SPACE_2).child(
                    action_button(
                        "details-slim-cache",
                        strings.details_slim_cache_action.clone(),
                        ActionTone::Secondary,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let actions = this.actions.clone();
                        let target_app = slim_app.clone();
                        let include_cfg = this.settings.intelligence.slim_include_config_by_default;
                        let bg = cx.background_executor().spawn(async move {
                            actions.plan_app_slimming(&target_app, include_cfg)
                        });
                        this._flow_task = Some(cx.spawn(async move |this, cx| {
                            let plan = bg.await;
                            let _ = this.update(cx, |view, cx| {
                                let strings = view.locale.strings();
                                let selected_count = plan.selected_targets().len();
                                let body = if selected_count == 0 {
                                    Strings::fill(
                                        &strings.details_slim_cache_empty,
                                        &[("app", &plan.app_name)],
                                    )
                                } else {
                                    Strings::fill(
                                        &strings.details_slim_cache_body,
                                        &[
                                            ("count", &selected_count.to_string()),
                                            ("size", &format_size_bytes(plan.selected_bytes())),
                                            (
                                                "protected",
                                                &plan.protected_user_data_skipped.to_string(),
                                            ),
                                        ],
                                    )
                                };
                                view.modal = Some(Modal::Notice {
                                    tone: NoticeTone::Info,
                                    title: Strings::fill(
                                        &strings.details_slim_cache_title,
                                        &[("app", &plan.app_name)],
                                    ),
                                    body,
                                    show_backups: false,
                                });
                                cx.notify();
                            });
                        }));
                    })),
                ),
            );
        }

        any.then(|| block.into_any_element())
    }

    pub(crate) fn render_appx_remove_confirm(
        &self,
        app: &InstalledApp,
        full_name: &str,
        is_system: bool,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = Strings::fill(
            &strings.appx_remove_confirm_body,
            &[("full_name", full_name)],
        );
        v_flex()
            .id("appx-remove-confirm-modal")
            .test_support()
            .w_full()
            .gap(metrics::SPACE_4)
            .child(
                div()
                    .text_size(metrics::FONT_LG)
                    .font_semibold()
                    .text_color(tokens.text)
                    .child(strings.appx_remove_confirm_title.clone()),
            )
            .child(notice_panel(
                NoticeTone::Warning,
                app.name.clone(),
                body,
                tokens,
            ))
            .when(is_system, |this| {
                this.child(notice_panel(
                    NoticeTone::Error,
                    strings.badge_system_component.clone(),
                    strings.appx_remove_system_warning.clone(),
                    tokens,
                ))
            })
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap(metrics::SPACE_2)
                    .child(
                        action_button(
                            "appx-remove-cancel",
                            strings.uninstall_cancel.clone(),
                            ActionTone::Secondary,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss_modal(window, cx);
                        })),
                    )
                    .child(
                        action_button(
                            "appx-remove-confirm",
                            strings.appx_remove_action.clone(),
                            ActionTone::Danger,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.confirm_appx_remove(window, cx);
                        })),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn render_force_removal_confirm(
        &self,
        app: &InstalledApp,
        plan: &ForceRemovalPlan,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = Strings::fill(&strings.force_remove_title, &[("app", &app.name)]);
        let scan_name = app.name.clone();
        let mut items = v_flex().w_full().gap(metrics::SPACE_2);
        for item in &plan.items {
            let (bg, fg, tag) = match item.tier {
                RiskTier::Standard => (tokens.muted, tokens.text_muted, "Standard"),
                RiskTier::HighRiskOptIn => (tokens.warning_subtle, tokens.warning, "High-risk"),
                RiskTier::HardForbidden => (tokens.danger_subtle, tokens.danger, "Blocked"),
            };
            items = items.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(metrics::SPACE_2)
                    .rounded(metrics::RADIUS_SM)
                    .border_1()
                    .border_color(tokens.border)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_2)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(metrics::FONT_XS)
                                    .font_family("Consolas")
                                    .truncate()
                                    .text_color(tokens.text)
                                    .child(target_label(&item.target)),
                            )
                            .child(
                                div()
                                    .text_size(metrics::FONT_XS)
                                    .text_color(tokens.text_muted)
                                    .child(item.reason.clone()),
                            ),
                    )
                    .child(pill(tag.to_string(), bg, fg)),
            );
        }
        v_flex()
            .id("force-removal-modal")
            .test_support()
            .w_full()
            .gap(metrics::SPACE_4)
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
                    .child(strings.force_remove_body.clone()),
            )
            .when(!plan.allowed_by_settings, |this| {
                this.child(notice_panel(
                    NoticeTone::Error,
                    strings.badge_system_component.clone(),
                    strings.force_remove_system_locked.clone(),
                    tokens,
                ))
            })
            .child(items)
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap(metrics::SPACE_2)
                    .child(
                        action_button(
                            "force-remove-cancel",
                            strings.close.clone(),
                            ActionTone::Secondary,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss_modal(window, cx);
                        })),
                    )
                    .when(plan.allowed_by_settings, |this| {
                        this.child(
                            action_button(
                                "force-remove-scan",
                                strings.force_remove_scan_action.clone(),
                                ActionTone::Warning,
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.start_target_leftover_scan(scan_name.clone(), window, cx);
                                },
                            )),
                        )
                    }),
            )
            .into_any_element()
    }

    pub(crate) fn render_permission_denied_modal(
        &self,
        recovery: &PermissionDeniedRecovery,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = Strings::fill(
            &strings.permission_denied_body,
            &[("operation", &recovery.operation)],
        );
        v_flex()
            .id("permission-denied-modal")
            .test_support()
            .w_full()
            .gap(metrics::SPACE_4)
            .child(state_view(
                IconName::TriangleAlert,
                tokens.warning,
                tokens,
                strings.permission_denied_title.clone(),
                body,
            ))
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap(metrics::SPACE_2)
                    .when(recovery.recommend_windows_settings, |this| {
                        this.child(
                            action_button(
                                "permission-open-settings",
                                strings.permission_denied_open_settings.clone(),
                                ActionTone::Secondary,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.dismiss_modal(window, cx);
                                    this.open_appx_in_settings_public(cx);
                                },
                            )),
                        )
                    })
                    .child(
                        action_button(
                            "permission-denied-close",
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

fn footprint_line(label: &str, bytes: u64, tokens: &theme::Tokens) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .text_size(metrics::FONT_XS)
        .child(div().text_color(tokens.text_muted).child(label.to_string()))
        .child(
            div()
                .font_medium()
                .text_color(tokens.text)
                .child(format_size_bytes(bytes)),
        )
        .into_any_element()
}
