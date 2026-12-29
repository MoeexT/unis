//! Settings page with left category rail, search filtering, clear L1/L2/L3 hierarchy, and About.

use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    Disableable as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    kbd::Kbd,
    radio::Radio,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use unis_core::{
    AppLanguage, DETAILS_PANE_DEFAULT_WIDTH, DiagnosticLogLevel, EffectiveMotion,
    LeftoverExclusions, StartupPage, UPDATE_ACCELERATION_PRESETS, UpdateChannel, build_info,
    normalize_mirror_route, normalize_proxy_setting,
};

use crate::components::{
    ActionTone, action_button, icon_input, notice_panel, search_input, state_view,
};
use crate::i18n::{Locale, Strings};
use crate::inventory::{InventoryView, Modal, SettingsErrorKind};
use crate::scroll_motion::{SmoothScroll, vertical_scrollbar_overlay};
use crate::task::NoticeTone;
use crate::theme::{self, metrics};

const CHANGELOG_MD: &str = include_str!("../../../CHANGELOG.md");
const LICENSE_TEXT: &str = include_str!("../../../LICENSE");
const THIRD_PARTY_LICENSES_MD: &str = include_str!("../../../THIRD_PARTY_LICENSES.md");

const DETAILS_WIDTH_COMPACT: u16 = 280;
const DETAILS_WIDTH_STANDARD: u16 = DETAILS_PANE_DEFAULT_WIDTH;
const DETAILS_WIDTH_WIDE: u16 = 380;

/// Top-level category selected in the Settings left rail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SettingsCategory {
    #[default]
    General,
    Appearance,
    Uninstall,
    Safety,
    Diagnostics,
    About,
}

/// One-shot motion for switching settings sub-pages. Direction is `1.0` when
/// moving down the rail and `-1.0` when moving back up.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SettingsCategoryMotion {
    pub started_at: Instant,
    pub direction: f32,
}

impl SettingsCategory {
    const PRIMARY: [Self; 6] = [
        Self::General,
        Self::Appearance,
        Self::Uninstall,
        Self::Safety,
        Self::Diagnostics,
        Self::About,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::General => "settings-cat-general",
            Self::Appearance => "settings-cat-appearance",
            Self::Uninstall => "settings-cat-uninstall",
            Self::Safety => "settings-cat-safety",
            Self::Diagnostics => "settings-cat-diagnostics",
            Self::About => "settings-cat-about",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings,
            Self::Appearance => IconName::Sparkles,
            Self::Uninstall => IconName::Broom,
            Self::Safety => IconName::TriangleAlert,
            Self::Diagnostics => IconName::Stethoscope,
            Self::About => IconName::Info,
        }
    }

    fn label(self, strings: &'static Strings) -> &'static str {
        match self {
            Self::General => &strings.settings_cat_general,
            Self::Appearance => &strings.settings_cat_appearance,
            Self::Uninstall => &strings.settings_cat_uninstall,
            Self::Safety => &strings.settings_cat_safety,
            Self::Diagnostics => &strings.settings_cat_updates,
            Self::About => &strings.settings_cat_about,
        }
    }

    fn hint(self, strings: &'static Strings) -> &'static str {
        match self {
            Self::General => &strings.settings_cat_general_hint,
            Self::Appearance => &strings.settings_cat_appearance_hint,
            Self::Uninstall => &strings.settings_cat_uninstall_hint,
            Self::Safety => &strings.settings_cat_safety_hint,
            Self::Diagnostics => &strings.settings_cat_updates_hint,
            Self::About => &strings.settings_cat_about_hint,
        }
    }
}

fn matches_query(query: &str, fields: &[&str]) -> bool {
    if query.is_empty() {
        return true;
    }
    fields.iter().any(|field| {
        field.to_ascii_lowercase().contains(query) || field.to_lowercase().contains(query)
    })
}

/// Level-1 category banner: unmistakable top-level section header with icon badge and rule.
fn l1_category_banner(
    icon: IconName,
    title: String,
    hint: String,
    tokens: &theme::Tokens,
) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .gap(metrics::SPACE_3)
        .pb(metrics::SPACE_3)
        .border_b_1()
        .border_color(tokens.border)
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(32.))
                .rounded(metrics::RADIUS_MD)
                .bg(tokens.accent_subtle)
                .flex_shrink_0()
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
                        .text_size(metrics::FONT_XL)
                        .font_bold()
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
        .into_any_element()
}

/// Level-2 section group: quiet muted header outside a raised bordered card containing L3 rows.
fn l2_card_group(
    title: String,
    rows: Vec<AnyElement>,
    tokens: &theme::Tokens,
) -> Option<AnyElement> {
    if rows.is_empty() {
        return None;
    }
    let mut card = v_flex()
        .w_full()
        .rounded(metrics::RADIUS_LG)
        .border_1()
        .border_color(tokens.border)
        .bg(tokens.raised)
        .overflow_hidden();
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            card = card.child(
                div()
                    .w_full()
                    .h(metrics::DIVIDER)
                    .flex_shrink_0()
                    .bg(tokens.border),
            );
        }
        card = card.child(row);
    }
    Some(
        v_flex()
            .w_full()
            .gap(metrics::SPACE_2)
            .child(
                div()
                    .px(metrics::SPACE_1)
                    .text_size(metrics::FONT_XS)
                    .font_semibold()
                    .text_color(tokens.text_muted)
                    .child(title),
            )
            .child(card)
            .into_any_element(),
    )
}

/// Level-3 setting row inside an L2 card: left label + description, right interactive control.
fn l3_row(title: String, hint: String, control: AnyElement, tokens: &theme::Tokens) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(metrics::SPACE_4)
        .px(metrics::SPACE_4)
        .py(metrics::SPACE_3)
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
                        .child(title),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(hint),
                ),
        )
        .child(div().flex_shrink_0().child(control))
        .into_any_element()
}

/// Level-3 setting row whose control needs full width underneath (such as multi-option chips).
fn l3_stacked_row(
    title: String,
    hint: String,
    control: AnyElement,
    tokens: &theme::Tokens,
) -> AnyElement {
    v_flex()
        .w_full()
        .gap(metrics::SPACE_2)
        .px(metrics::SPACE_4)
        .py(metrics::SPACE_3)
        .child(
            v_flex()
                .w_full()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(metrics::FONT_SM)
                        .font_medium()
                        .text_color(tokens.text)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(hint),
                ),
        )
        .child(control)
        .into_any_element()
}

fn chip_button(
    id: &'static str,
    label: String,
    selected: bool,
    tokens: &theme::Tokens,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    h_flex()
        .id(id)
        .test_support()
        .cursor_pointer()
        .items_center()
        .gap(metrics::SPACE_1)
        .rounded(metrics::RADIUS_MD)
        .border_1()
        .border_color(if selected {
            tokens.accent
        } else {
            tokens.border
        })
        .bg(if selected {
            tokens.accent_subtle
        } else {
            tokens.muted
        })
        .px(metrics::SPACE_2)
        .py(px(4.))
        .text_size(metrics::FONT_XS)
        .font_medium()
        .text_color(if selected {
            tokens.accent_text
        } else {
            tokens.text
        })
        .hover(|this| {
            this.bg(if selected {
                tokens.accent_subtle
            } else {
                tokens.hover
            })
        })
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

/// Full-width disclosure row used by About for release notes and license notices.
fn about_disclosure_row(
    id: &'static str,
    icon: IconName,
    title: String,
    hint: String,
    expanded: bool,
    tokens: &theme::Tokens,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    h_flex()
        .id(id)
        .test_support()
        .cursor_pointer()
        .w_full()
        .items_center()
        .gap(metrics::SPACE_3)
        .px(metrics::SPACE_4)
        .py(metrics::SPACE_3)
        .when(expanded, |this| this.bg(tokens.muted))
        .hover(|this| this.bg(tokens.hover))
        .on_click(on_click)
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
                        .text_size(metrics::FONT_SM)
                        .font_medium()
                        .text_color(tokens.text)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(hint),
                ),
        )
        .child(
            Icon::new(if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .with_size(metrics::ICON_SM)
            .text_color(tokens.text_muted),
        )
        .into_any_element()
}

impl InventoryView {
    pub(crate) fn select_settings_category(
        &mut self,
        category: SettingsCategory,
        cx: &mut Context<Self>,
    ) {
        if self.settings_category == category {
            return;
        }
        self.apply_settings_category(category, cx);
        if self.page == crate::inventory::InventoryPage::Settings {
            self.record_navigation(crate::inventory::InventoryLocation::Settings(category));
        }
    }

    pub(crate) fn apply_settings_category(
        &mut self,
        category: SettingsCategory,
        cx: &mut Context<Self>,
    ) {
        if self.settings_category == category {
            return;
        }
        let previous_index = SettingsCategory::PRIMARY
            .iter()
            .position(|candidate| *candidate == self.settings_category)
            .unwrap_or(0);
        let next_index = SettingsCategory::PRIMARY
            .iter()
            .position(|candidate| *candidate == category)
            .unwrap_or(previous_index);
        self.settings_category = category;
        self.settings_scroll.set_offset(point(px(0.), px(0.)));
        let spec = theme::motion_spec(theme::effective_motion(cx));
        self.settings_motion = (!spec.content_fade.is_zero()).then_some(SettingsCategoryMotion {
            started_at: cx.background_executor().now(),
            direction: if next_index >= previous_index {
                1.0
            } else {
                -1.0
            },
        });
        cx.notify();
    }

    pub(crate) fn render_settings_page(
        &mut self,
        strings: &'static Strings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = theme::tokens(cx);
        let raw_query = self.settings_search.read(cx).value().to_string();
        let query = raw_query.trim().to_lowercase();
        let searching = !query.is_empty();

        let mut body = v_flex()
            .id("settings-content-column")
            .test_support()
            .w_full()
            .max_w(metrics::SETTINGS_CONTENT_WIDTH)
            .gap(metrics::SPACE_6);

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

        let categories: Vec<SettingsCategory> = if searching {
            SettingsCategory::PRIMARY.to_vec()
        } else {
            vec![self.settings_category]
        };

        let mut rendered_sections = 0usize;
        for category in categories {
            if let Some(section) =
                self.render_settings_category(category, &query, strings, &tokens, cx)
            {
                body = body.child(section);
                rendered_sections += 1;
            }
        }

        if rendered_sections == 0 && searching {
            body = body.child(
                div()
                    .id("settings-no-matches")
                    .test_support()
                    .w_full()
                    .py(metrics::SPACE_6)
                    .child(state_view(
                        IconName::Search,
                        tokens.text_muted,
                        &tokens,
                        strings.settings_no_matches.clone(),
                        strings.no_results_body.clone(),
                    )),
            );
        }

        let spec = theme::motion_spec(theme::effective_motion(cx));
        let now = cx.background_executor().now();
        let mut content_opacity = 1.0;
        let mut content_offset = px(0.);
        if let Some(motion) = self.settings_motion {
            let progress = theme::motion_progress(motion.started_at, now, spec.content_fade);
            if progress >= 1.0 || spec.content_fade.is_zero() {
                self.settings_motion = None;
            } else {
                theme::request_render_frame(window, cx.entity().entity_id());
                let eased = theme::ease_out_cubic(progress);
                content_opacity = theme::entrance_opacity(eased);
                content_offset = spec.content_offset * (1.0 - eased) * motion.direction;
            }
        }
        let content = v_flex()
            .id("settings-content-motion")
            .test_support()
            .w_full()
            .items_center()
            .opacity(content_opacity)
            .relative()
            .left(content_offset)
            .child(body.into_any_element());
        let scroll_handle = self.settings_scroll.clone();
        let smooth = matches!(self.resolved_appearance.motion, EffectiveMotion::Full);
        let scroll_body = v_flex()
            .id("settings-scroll-body")
            .test_support()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_hidden()
            .child(SmoothScroll::new(
                "settings-smooth-scroll",
                self.settings_scroll.clone(),
                v_flex()
                    .id("settings-scroll-area")
                    .test_support()
                    .size_full()
                    .track_scroll(&scroll_handle)
                    .overflow_y_scroll()
                    .items_center()
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_5)
                    .child(content),
                smooth,
            ))
            .child(
                vertical_scrollbar_overlay("settings-scrollbar-overlay", &scroll_handle)
                    .test_support(),
            );

        let header = h_flex()
            .flex_shrink_0()
            .w_full()
            .items_center()
            .justify_between()
            .gap(metrics::SPACE_4)
            .border_b_1()
            .border_color(tokens.border)
            .bg(theme::page_background(&self.resolved_appearance, &tokens))
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_3)
            .child(
                h_flex()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .min_w_0()
                    .child(
                        Icon::new(IconName::Settings)
                            .with_size(metrics::ICON_MD)
                            .text_color(tokens.accent),
                    )
                    .child(
                        div()
                            .text_size(metrics::FONT_XL)
                            .font_semibold()
                            .text_color(tokens.text)
                            .child(strings.settings.clone()),
                    ),
            )
            .child(
                div()
                    .id("settings-search")
                    .test_support()
                    .w(px(220.))
                    .flex_shrink_0()
                    .child(search_input(
                        &self.settings_search,
                        strings.settings_search_placeholder.clone(),
                        &tokens,
                    )),
            );

        let rail = self.render_settings_rail(searching, strings, &tokens, cx);

        let content_row = h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_stretch()
            .overflow_hidden()
            .child(rail)
            .child(scroll_body);

        let footer = h_flex()
            .id("settings-footer")
            .test_support()
            .flex_shrink_0()
            .w_full()
            .justify_end()
            .border_t_1()
            .border_color(tokens.border)
            .bg(tokens.chrome)
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_3)
            .child(self.render_settings_footer(strings, cx));

        v_flex()
            .id("settings-page")
            .test_support()
            .size_full()
            .min_h_0()
            .bg(theme::page_background(&self.resolved_appearance, &tokens))
            .child(header)
            .child(content_row)
            .child(footer)
            .into_any_element()
    }

    fn render_settings_rail(
        &self,
        searching: bool,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rail = v_flex()
            .id("settings-category-rail")
            .test_support()
            .w(px(184.))
            .flex_shrink_0()
            .h_full()
            .border_r_1()
            .border_color(tokens.border)
            .bg(tokens.chrome)
            .px(metrics::SPACE_2)
            .py(metrics::SPACE_3)
            .gap(px(2.));

        for category in SettingsCategory::PRIMARY {
            let active = !searching && self.settings_category == category;
            rail = rail.child(self.render_rail_item(category, active, strings, tokens, cx));
        }

        rail.into_any_element()
    }

    fn render_rail_item(
        &self,
        category: SettingsCategory,
        active: bool,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .id(category.id())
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
                this.select_settings_category(category, cx);
            }))
            .child(
                Icon::new(category.icon())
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
                    .child(category.label(strings)),
            )
            .into_any_element()
    }

    fn render_settings_category(
        &self,
        category: SettingsCategory,
        query: &str,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let content: Vec<AnyElement> = match category {
            SettingsCategory::General => self.render_general_category(query, strings, tokens, cx),
            SettingsCategory::Appearance => {
                self.render_appearance_category(query, strings, tokens, cx)
            }
            SettingsCategory::Uninstall => {
                self.render_uninstall_category(query, strings, tokens, cx)
            }
            SettingsCategory::Safety => self.render_safety_category(query, strings, tokens, cx),
            SettingsCategory::Diagnostics => {
                self.render_diagnostics_category(query, strings, tokens, cx)
            }
            SettingsCategory::About => self.render_about_category(query, strings, tokens, cx),
        };
        if content.is_empty() {
            return None;
        }
        let mut section = v_flex()
            .w_full()
            .gap(metrics::SPACE_4)
            .child(l1_category_banner(
                category.icon(),
                category.label(strings).to_string(),
                category.hint(strings).to_string(),
                tokens,
            ));
        for group in content {
            section = section.child(group);
        }
        Some(section.into_any_element())
    }

    fn render_general_category(
        &self,
        query: &str,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut groups = Vec::new();

        // Group 1: Language & startup
        let mut startup_rows = Vec::new();
        if matches_query(
            query,
            &[
                &strings.settings_language,
                &strings.settings_language_hint,
                &strings.language_zh_cn,
                &strings.language_zh_tw,
                &strings.language_en,
                "language",
                "locale",
                "english",
            ],
        ) {
            let controls = h_flex()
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
                    Radio::new("settings-language-zh-tw")
                        .label(strings.language_zh_tw.clone())
                        .checked(self.locale == Locale::ZhTw)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_language_preference(AppLanguage::ZhTw, window, cx);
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
            startup_rows.push(l3_row(
                strings.settings_language.clone(),
                strings.settings_language_hint.clone(),
                controls,
                tokens,
            ));
        }

        if matches_query(
            query,
            &[
                &strings.settings_startup_page,
                &strings.settings_startup_page_hint,
                "startup",
                "tab",
            ],
        ) {
            let startup_choices = [
                (
                    "settings-startup-software",
                    StartupPage::Software,
                    &strings.page_software,
                ),
                (
                    "settings-startup-store",
                    StartupPage::StoreApps,
                    &strings.page_store_apps,
                ),
                (
                    "settings-startup-system",
                    StartupPage::SystemComponents,
                    &strings.page_system_components,
                ),
                (
                    "settings-startup-updates",
                    StartupPage::Updates,
                    &strings.page_updates,
                ),
                (
                    "settings-startup-history",
                    StartupPage::History,
                    &strings.page_history,
                ),
            ];
            let mut chips = h_flex().flex_wrap().gap(metrics::SPACE_2);
            for (id, page, label) in startup_choices {
                chips = chips.child(chip_button(
                    id,
                    label.clone(),
                    self.settings.startup_page == page,
                    tokens,
                    cx.listener(move |this, _, _, cx| {
                        this.settings.startup_page = page;
                        this.note_settings_changed(cx);
                    }),
                ));
            }
            startup_rows.push(l3_stacked_row(
                strings.settings_startup_page.clone(),
                strings.settings_startup_page_hint.clone(),
                chips.into_any_element(),
                tokens,
            ));
        }

        if matches_query(
            query,
            &[
                &strings.settings_remember_window,
                &strings.settings_remember_window_hint,
                "window",
                "size",
                "position",
                "placement",
            ],
        ) {
            let controls = h_flex()
                .items_center()
                .gap(metrics::SPACE_2)
                .when(self.settings.window_placement.is_some(), |this| {
                    this.child(
                        Button::new("settings-reset-window")
                            .secondary()
                            .xsmall()
                            .label(strings.settings_reset_window.clone())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.window_placement = None;
                                this.note_settings_changed(cx);
                            })),
                    )
                })
                .child(
                    Switch::new("settings-remember-window")
                        .checked(self.settings.remember_window_placement)
                        .accessibility_label(strings.settings_remember_window.clone())
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.settings.remember_window_placement = *checked;
                            if !*checked {
                                this.settings.window_placement = None;
                            }
                            this.note_settings_changed(cx);
                        })),
                )
                .into_any_element();
            startup_rows.push(l3_row(
                strings.settings_remember_window.clone(),
                strings.settings_remember_window_hint.clone(),
                controls,
                tokens,
            ));
        }

        if matches_query(
            query,
            &[
                &strings.settings_single_instance,
                &strings.settings_single_instance_hint,
                "single",
                "instance",
                "mutex",
            ],
        ) {
            startup_rows.push(l3_row(
                strings.settings_single_instance.clone(),
                strings.settings_single_instance_hint.clone(),
                Switch::new("settings-single-instance")
                    .checked(self.settings.single_instance)
                    .accessibility_label(strings.settings_single_instance.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.single_instance = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }

        if let Some(card) = l2_card_group(
            strings.settings_group_general_startup.clone(),
            startup_rows,
            tokens,
        ) {
            groups.push(card);
        }

        // Group 2: Keyboard shortcuts (placed above Layout so Layout's Reset columns sits at bottom of General)
        if matches_query(
            query,
            &[
                &strings.settings_group_general_shortcuts,
                &strings.shortcuts_search,
                &strings.shortcuts_locator,
                &strings.shortcuts_uninstall,
                "keyboard",
                "shortcut",
                "hotkey",
            ],
        ) {
            let shortcuts = [
                ("Ctrl+F", &strings.shortcuts_search),
                ("Ctrl+L", &strings.shortcuts_locator),
                ("Delete", &strings.shortcuts_uninstall),
                ("Ctrl+1–7", &strings.shortcuts_switch_tabs),
                ("Ctrl+Tab", &strings.shortcuts_cycle_tabs),
                ("Esc", &strings.shortcuts_close),
            ];
            let rows: Vec<AnyElement> = shortcuts
                .into_iter()
                .map(|(keys, desc)| {
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .px(metrics::SPACE_4)
                        .py(metrics::SPACE_2)
                        .child(
                            div()
                                .text_size(metrics::FONT_SM)
                                .text_color(tokens.text)
                                .child(desc.clone()),
                        )
                        .child(Kbd::label(keys))
                        .into_any_element()
                })
                .collect();
            if let Some(card) = l2_card_group(
                strings.settings_group_general_shortcuts.clone(),
                rows,
                tokens,
            ) {
                groups.push(card);
            }
        }

        // Group 3: Workspace & layout
        let mut layout_rows = Vec::new();
        if matches_query(
            query,
            &[
                &strings.settings_details_visible,
                &strings.settings_details_visible_hint,
                "details",
                "pane",
            ],
        ) {
            layout_rows.push(l3_row(
                strings.settings_details_visible.clone(),
                strings.settings_details_visible_hint.clone(),
                Switch::new("settings-details-visible")
                    .checked(self.settings.details_pane_visible)
                    .accessibility_label(strings.settings_details_visible.clone())
                    .on_click(cx.listener(|this, checked: &bool, window, cx| {
                        this.set_details_pane_visible(*checked, window, cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }

        if matches_query(
            query,
            &[
                &strings.settings_details_width,
                &strings.settings_details_width_hint,
                "details",
                "width",
            ],
        ) {
            let widths = [
                (
                    "settings-details-compact",
                    DETAILS_WIDTH_COMPACT,
                    &strings.settings_details_compact,
                ),
                (
                    "settings-details-standard",
                    DETAILS_WIDTH_STANDARD,
                    &strings.settings_details_standard,
                ),
                (
                    "settings-details-wide",
                    DETAILS_WIDTH_WIDE,
                    &strings.settings_details_wide,
                ),
            ];
            let mut chips = h_flex().flex_wrap().gap(metrics::SPACE_2);
            for (id, width, label) in widths {
                chips = chips.child(chip_button(
                    id,
                    label.clone(),
                    self.settings.details_pane_width == width,
                    tokens,
                    cx.listener(move |this, _, window, cx| {
                        this.settings.details_pane_width = width;
                        this.update_column_fit(window, cx);
                        this.note_settings_changed(cx);
                    }),
                ));
            }
            layout_rows.push(l3_row(
                strings.settings_details_width.clone(),
                strings.settings_details_width_hint.clone(),
                chips.into_any_element(),
                tokens,
            ));
        }

        if matches_query(
            query,
            &[
                &strings.settings_visible_columns,
                &strings.settings_visible_columns_hint,
                "columns",
                "publisher",
                "version",
                "size",
                "date",
            ],
        ) {
            let vis = self.settings.visible_columns;
            let checks = h_flex()
                .flex_wrap()
                .gap(metrics::SPACE_3)
                .child(
                    Checkbox::new("settings-col-publisher")
                        .label(strings.col_publisher.clone())
                        .checked(vis.publisher)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.settings.visible_columns.publisher = *checked;
                            this.sync_visible_columns(cx);
                            this.note_settings_changed(cx);
                        })),
                )
                .child(
                    Checkbox::new("settings-col-version")
                        .label(strings.col_version.clone())
                        .checked(vis.version)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.settings.visible_columns.version = *checked;
                            this.sync_visible_columns(cx);
                            this.note_settings_changed(cx);
                        })),
                )
                .child(
                    Checkbox::new("settings-col-size")
                        .label(strings.col_size.clone())
                        .checked(vis.size)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.settings.visible_columns.size = *checked;
                            this.sync_visible_columns(cx);
                            this.note_settings_changed(cx);
                        })),
                )
                .child(
                    Checkbox::new("settings-col-install-date")
                        .label(strings.col_install_date.clone())
                        .checked(vis.install_date)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.settings.visible_columns.install_date = *checked;
                            this.sync_visible_columns(cx);
                            this.note_settings_changed(cx);
                        })),
                )
                .into_any_element();
            layout_rows.push(l3_stacked_row(
                strings.settings_visible_columns.clone(),
                strings.settings_visible_columns_hint.clone(),
                checks,
                tokens,
            ));
        }

        if matches_query(
            query,
            &[
                &strings.settings_columns,
                &strings.settings_columns_hint,
                &strings.settings_reset_columns,
                "columns",
                "width",
                "reset",
            ],
        ) {
            layout_rows.push(l3_row(
                strings.settings_columns.clone(),
                strings.settings_columns_hint.clone(),
                Button::new("settings-reset-columns")
                    .secondary()
                    .xsmall()
                    .icon(IconName::RefreshCw)
                    .label(strings.settings_reset_columns.clone())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reset_column_widths(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }

        if let Some(card) = l2_card_group(
            strings.settings_group_general_layout.clone(),
            layout_rows,
            tokens,
        ) {
            groups.push(card);
        }

        groups
    }

    fn render_appearance_category(
        &self,
        query: &str,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !matches_query(
            query,
            &[
                &strings.settings_appearance,
                &strings.settings_theme,
                &strings.settings_accent,
                &strings.settings_base_palette,
                &strings.settings_surface_pattern,
                &strings.settings_material,
                &strings.settings_motion,
                &strings.settings_group_theme_colors,
                &strings.settings_group_window,
                &strings.settings_group_motion,
                "theme",
                "dark",
                "light",
                "color",
                "accent",
                "palette",
                "gradient",
                "solid",
                "acrylic",
                "mica",
                "material",
                "motion",
                "animation",
            ],
        ) {
            return Vec::new();
        }
        vec![self.render_settings_appearance(strings, tokens, cx)]
    }

    fn render_uninstall_category(
        &self,
        query: &str,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut groups = Vec::new();

        // Group 1: Uninstall workflow
        let mut flow_rows = Vec::new();
        if matches_query(
            query,
            &[
                &strings.settings_confirm_delete,
                &strings.settings_confirm_delete_hint,
                "delete",
                "confirm",
                "uninstall",
            ],
        ) {
            flow_rows.push(l3_row(
                strings.settings_confirm_delete.clone(),
                strings.settings_confirm_delete_hint.clone(),
                Switch::new("settings-confirm-delete")
                    .checked(self.settings.confirm_delete_shortcut)
                    .accessibility_label(strings.settings_confirm_delete.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.confirm_delete_shortcut = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_auto_scan,
                &strings.settings_auto_scan_hint,
                "auto",
                "scan",
                "leftover",
            ],
        ) {
            flow_rows.push(l3_row(
                strings.settings_auto_scan.clone(),
                strings.settings_auto_scan_hint.clone(),
                Switch::new("settings-auto-scan")
                    .checked(self.settings.auto_scan_after_uninstall)
                    .accessibility_label(strings.settings_auto_scan.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.auto_scan_after_uninstall = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_timeout,
                &strings.settings_timeout_hint,
                "timeout",
                "minutes",
            ],
        ) {
            let options = [
                ("settings-timeout-10", 10 * 60u32, "10"),
                ("settings-timeout-30", 30 * 60u32, "30"),
                ("settings-timeout-60", 60 * 60u32, "60"),
            ];
            let mut chips = h_flex().flex_wrap().gap(metrics::SPACE_2);
            for (id, secs, mins) in options {
                let label = Strings::fill(&strings.settings_timeout_minutes, &[("minutes", mins)]);
                chips = chips.child(chip_button(
                    id,
                    label,
                    self.settings.uninstall_timeout_secs == secs,
                    tokens,
                    cx.listener(move |this, _, _, cx| {
                        this.settings.uninstall_timeout_secs = secs;
                        this.note_settings_changed(cx);
                    }),
                ));
            }
            flow_rows.push(l3_row(
                strings.settings_timeout.clone(),
                strings.settings_timeout_hint.clone(),
                chips.into_any_element(),
                tokens,
            ));
        }
        if let Some(card) = l2_card_group(
            strings.settings_group_uninstall_flow.clone(),
            flow_rows,
            tokens,
        ) {
            groups.push(card);
        }

        // Group 2: Backup defaults
        let mut backup_rows = Vec::new();
        if matches_query(
            query,
            &[
                &strings.settings_default_backup,
                &strings.settings_default_backup_hint,
                "backup",
                "quarantine",
            ],
        ) {
            backup_rows.push(l3_row(
                strings.settings_default_backup.clone(),
                strings.settings_default_backup_hint.clone(),
                Switch::new("settings-default-backup")
                    .checked(self.settings.default_backup_before_cleanup)
                    .accessibility_label(strings.settings_default_backup.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.default_backup_before_cleanup = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_backup_retention,
                &strings.settings_backup_retention_hint,
                "retention",
                "days",
                "backup",
            ],
        ) {
            let options: [(&'static str, u16, String); 4] = [
                (
                    "settings-retention-off",
                    0,
                    strings.settings_option_off.clone(),
                ),
                (
                    "settings-retention-14",
                    14,
                    Strings::fill(&strings.settings_backup_retention_days, &[("days", "14")]),
                ),
                (
                    "settings-retention-30",
                    30,
                    Strings::fill(&strings.settings_backup_retention_days, &[("days", "30")]),
                ),
                (
                    "settings-retention-90",
                    90,
                    Strings::fill(&strings.settings_backup_retention_days, &[("days", "90")]),
                ),
            ];
            let mut chips = h_flex().flex_wrap().gap(metrics::SPACE_2);
            for (id, days, label) in options {
                chips = chips.child(chip_button(
                    id,
                    label,
                    self.settings.backup_retention_days == days,
                    tokens,
                    cx.listener(move |this, _, _, cx| {
                        this.settings.backup_retention_days = days;
                        this.note_settings_changed(cx);
                    }),
                ));
            }
            backup_rows.push(l3_row(
                strings.settings_backup_retention.clone(),
                strings.settings_backup_retention_hint.clone(),
                chips.into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_backup_warn_mb,
                &strings.settings_backup_warn_mb_hint,
                "backup",
                "size",
                "mb",
            ],
        ) {
            let options: [(&'static str, u32, String); 4] = [
                (
                    "settings-warn-mb-off",
                    0,
                    strings.settings_option_off.clone(),
                ),
                ("settings-warn-mb-256", 256, "256 MB".to_string()),
                ("settings-warn-mb-512", 512, "512 MB".to_string()),
                ("settings-warn-mb-1024", 1024, "1 GB".to_string()),
            ];
            let mut chips = h_flex().flex_wrap().gap(metrics::SPACE_2);
            for (id, mb, label) in options {
                chips = chips.child(chip_button(
                    id,
                    label,
                    self.settings.backup_warn_mb == mb,
                    tokens,
                    cx.listener(move |this, _, _, cx| {
                        this.settings.backup_warn_mb = mb;
                        this.note_settings_changed(cx);
                    }),
                ));
            }
            backup_rows.push(l3_row(
                strings.settings_backup_warn_mb.clone(),
                strings.settings_backup_warn_mb_hint.clone(),
                chips.into_any_element(),
                tokens,
            ));
        }
        if let Some(card) = l2_card_group(
            strings.settings_group_backup_defaults.clone(),
            backup_rows,
            tokens,
        ) {
            groups.push(card);
        }

        // Group 3: Smart hints & discovery
        let mut intel_rows = Vec::new();
        let intel = &self.settings.intelligence;
        if matches_query(
            query,
            &[
                &strings.settings_bg_sizing,
                &strings.settings_bg_sizing_hint,
                "disk",
                "size",
                "footprint",
            ],
        ) {
            intel_rows.push(l3_row(
                strings.settings_bg_sizing.clone(),
                strings.settings_bg_sizing_hint.clone(),
                Switch::new("settings-bg-sizing")
                    .checked(intel.background_disk_sizing)
                    .accessibility_label(strings.settings_bg_sizing.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.intelligence.background_disk_sizing = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_silent_hints,
                &strings.settings_silent_hints_hint,
                "silent",
                "fingerprint",
                "installer",
            ],
        ) {
            intel_rows.push(l3_row(
                strings.settings_silent_hints.clone(),
                strings.settings_silent_hints_hint.clone(),
                Switch::new("settings-silent-hints")
                    .checked(intel.silent_switch_hints)
                    .accessibility_label(strings.settings_silent_hints.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.intelligence.silent_switch_hints = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_semantic_hints,
                &strings.settings_semantic_hints_hint,
                "semantic",
                "saves",
                "cache",
            ],
        ) {
            intel_rows.push(l3_row(
                strings.settings_semantic_hints.clone(),
                strings.settings_semantic_hints_hint.clone(),
                Switch::new("settings-semantic-hints")
                    .checked(intel.semantic_leftover_hints)
                    .accessibility_label(strings.settings_semantic_hints.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.intelligence.semantic_leftover_hints = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_reappearance_alerts,
                &strings.settings_reappearance_alerts_hint,
                "reappear",
                "reinstalled",
            ],
        ) {
            intel_rows.push(l3_row(
                strings.settings_reappearance_alerts.clone(),
                strings.settings_reappearance_alerts_hint.clone(),
                Switch::new("settings-reappearance-alerts")
                    .checked(intel.reappearance_alerts)
                    .accessibility_label(strings.settings_reappearance_alerts.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.intelligence.reappearance_alerts = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_cohort_hints,
                &strings.settings_cohort_hints_hint,
                "cohort",
                "bundle",
            ],
        ) {
            intel_rows.push(l3_row(
                strings.settings_cohort_hints.clone(),
                strings.settings_cohort_hints_hint.clone(),
                Switch::new("settings-cohort-hints")
                    .checked(intel.install_cohort_hints)
                    .accessibility_label(strings.settings_cohort_hints.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.intelligence.install_cohort_hints = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_slim_config,
                &strings.settings_slim_config_hint,
                "slim",
                "cache",
                "config",
                "reset",
            ],
        ) {
            intel_rows.push(l3_row(
                strings.settings_slim_config.clone(),
                strings.settings_slim_config_hint.clone(),
                Switch::new("settings-slim-config")
                    .checked(intel.slim_include_config_by_default)
                    .accessibility_label(strings.settings_slim_config.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.intelligence.slim_include_config_by_default = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if let Some(card) = l2_card_group(
            strings.settings_group_intelligence.clone(),
            intel_rows,
            tokens,
        ) {
            groups.push(card);
        }

        // Group 4: Exclusions & custom rules
        let mut excl_rows = Vec::new();
        if matches_query(
            query,
            &[
                &strings.settings_exclusions_title,
                &strings.settings_exclusions_hint,
                "exclusion",
                "ignore",
            ],
        ) {
            let count = self.settings.exclusions.total_count();
            let summary = if count == 0 {
                strings.settings_exclusions_empty.clone()
            } else {
                Strings::fill(
                    &strings.settings_exclusions_count,
                    &[("count", &count.to_string())],
                )
            };
            let control = h_flex()
                .items_center()
                .gap(metrics::SPACE_2)
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(summary),
                )
                .when(count > 0, |this| {
                    this.child(
                        Button::new("settings-exclusions-clear")
                            .secondary()
                            .xsmall()
                            .label(strings.settings_exclusions_clear.clone())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.exclusions = LeftoverExclusions::default();
                                this.note_settings_changed(cx);
                            })),
                    )
                })
                .into_any_element();
            excl_rows.push(l3_row(
                strings.settings_exclusions_title.clone(),
                strings.settings_exclusions_hint.clone(),
                control,
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_custom_rules,
                &strings.settings_custom_rules_hint,
                "rules",
                "json",
            ],
        ) {
            let path_text = self
                .settings
                .custom_rules_path
                .clone()
                .unwrap_or_else(|| strings.settings_custom_rules_default.clone());
            excl_rows.push(l3_row(
                strings.settings_custom_rules.clone(),
                strings.settings_custom_rules_hint.clone(),
                div()
                    .text_size(metrics::FONT_XS)
                    .font_family("Consolas")
                    .text_color(tokens.text_muted)
                    .child(path_text)
                    .into_any_element(),
                tokens,
            ));
        }
        if let Some(card) =
            l2_card_group(strings.settings_group_exclusions.clone(), excl_rows, tokens)
        {
            groups.push(card);
        }

        groups
    }

    fn render_safety_category(
        &self,
        query: &str,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut groups = Vec::new();
        let hr = &self.settings.high_risk;

        if matches_query(
            query,
            &[
                &strings.settings_safety_floor_title,
                &strings.settings_safety_floor_body,
                "safety",
                "high-risk",
                "system",
                "protected",
            ],
        ) {
            groups.push(
                notice_panel(
                    NoticeTone::Warning,
                    strings.settings_safety_floor_title.clone(),
                    strings.settings_safety_floor_body.clone(),
                    tokens,
                )
                .into_any_element(),
            );
        }

        let mut hr_rows = Vec::new();
        if matches_query(
            query,
            &[
                &strings.settings_hr_system_components,
                &strings.settings_hr_system_components_hint,
                "system",
                "component",
                "risk",
            ],
        ) {
            hr_rows.push(l3_row(
                strings.settings_hr_system_components.clone(),
                strings.settings_hr_system_components_hint.clone(),
                Switch::new("settings-hr-system-components")
                    .checked(hr.allow_system_components)
                    .color(tokens.warning)
                    .accessibility_label(strings.settings_hr_system_components.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.high_risk.allow_system_components = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_hr_non_allowlisted,
                &strings.settings_hr_non_allowlisted_hint,
                "allow-list",
                "custom",
                "path",
                "risk",
            ],
        ) {
            hr_rows.push(l3_row(
                strings.settings_hr_non_allowlisted.clone(),
                strings.settings_hr_non_allowlisted_hint.clone(),
                Switch::new("settings-hr-non-allowlisted")
                    .checked(hr.allow_non_allowlisted_paths)
                    .color(tokens.warning)
                    .accessibility_label(strings.settings_hr_non_allowlisted.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.high_risk.allow_non_allowlisted_paths = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_hr_process_term,
                &strings.settings_hr_process_term_hint,
                "process",
                "lock",
                "terminate",
                "kill",
            ],
        ) {
            hr_rows.push(l3_row(
                strings.settings_hr_process_term.clone(),
                strings.settings_hr_process_term_hint.clone(),
                Switch::new("settings-hr-process-term")
                    .checked(hr.allow_process_termination)
                    .color(tokens.warning)
                    .accessibility_label(strings.settings_hr_process_term.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.high_risk.allow_process_termination = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_hr_appx_removal,
                &strings.settings_hr_appx_removal_hint,
                "appx",
                "msix",
                "store",
            ],
        ) {
            hr_rows.push(l3_row(
                strings.settings_hr_appx_removal.clone(),
                strings.settings_hr_appx_removal_hint.clone(),
                Switch::new("settings-hr-appx-removal")
                    .checked(hr.allow_appx_removal)
                    .color(tokens.warning)
                    .accessibility_label(strings.settings_hr_appx_removal.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.high_risk.allow_appx_removal = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if let Some(card) = l2_card_group(strings.settings_group_high_risk.clone(), hr_rows, tokens)
        {
            groups.push(card);
        }

        // Windows integration
        let mut int_rows = Vec::new();
        let integration = &self.settings.integration;
        if matches_query(
            query,
            &[
                &strings.settings_cli_path,
                &strings.settings_cli_path_hint,
                "path",
                "cli",
                "terminal",
            ],
        ) {
            int_rows.push(l3_row(
                strings.settings_cli_path.clone(),
                strings.settings_cli_path_hint.clone(),
                Switch::new("settings-cli-path")
                    .checked(integration.cli_on_path)
                    .accessibility_label(strings.settings_cli_path.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.toggle_cli_path_integration(*checked, cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_explorer_menu,
                &strings.settings_explorer_menu_hint,
                "explorer",
                "context",
                "menu",
                "shell",
            ],
        ) {
            int_rows.push(l3_row(
                strings.settings_explorer_menu.clone(),
                strings.settings_explorer_menu_hint.clone(),
                Switch::new("settings-explorer-menu")
                    .checked(integration.explorer_context_menu)
                    .accessibility_label(strings.settings_explorer_menu.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.toggle_explorer_menu_integration(*checked, cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if let Some(card) =
            l2_card_group(strings.settings_group_integration.clone(), int_rows, tokens)
        {
            groups.push(card);
        }

        // Portable app directories
        let mut portable_rows = Vec::new();
        if matches_query(
            query,
            &[
                &strings.settings_portable_roots,
                &strings.settings_portable_roots_hint,
                "portable",
                "green",
                "folder",
            ],
        ) {
            let mut list = v_flex().w_full().gap(metrics::SPACE_2).child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .child(
                        div()
                            .id("settings-portable-input")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .child(icon_input(
                                &self.portable_root_input,
                                strings.settings_portable_roots.clone(),
                                IconName::FolderOpen,
                                tokens,
                            )),
                    )
                    .child(
                        action_button(
                            "settings-portable-add",
                            strings.settings_portable_add.clone(),
                            ActionTone::Secondary,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            let raw = this.portable_root_input.read(cx).value().to_string();
                            match unis_app::register_portable_root(&mut this.settings, &raw) {
                                Ok(_) => {
                                    this.portable_root_error = None;
                                    this.portable_root_input.update(cx, |input, cx| {
                                        input.set_value("", window, cx);
                                    });
                                    this.note_settings_changed(cx);
                                }
                                Err(detail) => {
                                    this.portable_root_error = Some(detail);
                                    cx.notify();
                                }
                            }
                        })),
                    ),
            );
            if let Some(error) = &self.portable_root_error {
                list = list.child(
                    div()
                        .id("settings-portable-error")
                        .test_support()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.danger)
                        .child(Strings::fill(
                            &strings.settings_portable_add_failed,
                            &[("detail", error.as_str())],
                        )),
                );
            }
            if self.settings.portable_roots.is_empty() {
                list = list.child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(strings.settings_portable_empty.clone()),
                );
            } else {
                for (idx, root) in self.settings.portable_roots.iter().enumerate() {
                    list = list.child(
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
                                    .font_family("Consolas")
                                    .text_color(tokens.text)
                                    .child(root.clone()),
                            )
                            .child(
                                Button::new(format!("settings-portable-remove-{idx}"))
                                    .secondary()
                                    .xsmall()
                                    .label(strings.settings_portable_remove.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if idx < this.settings.portable_roots.len() {
                                            this.settings.portable_roots.remove(idx);
                                            this.portable_root_error = None;
                                            this.note_settings_changed(cx);
                                        }
                                    })),
                            ),
                    );
                }
            }
            portable_rows.push(l3_stacked_row(
                strings.settings_portable_roots.clone(),
                strings.settings_portable_roots_hint.clone(),
                list.into_any_element(),
                tokens,
            ));
        }
        if let Some(card) = l2_card_group(
            strings.settings_group_portable.clone(),
            portable_rows,
            tokens,
        ) {
            groups.push(card);
        }

        groups
    }

    fn render_update_settings(
        &self,
        query: &str,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut upd_rows = Vec::new();
        if matches_query(
            query,
            &[
                &strings.settings_update_auto,
                &strings.settings_update_auto_hint,
                "update",
                "release",
                "check",
            ],
        ) {
            upd_rows.push(l3_row(
                strings.settings_update_auto.clone(),
                strings.settings_update_auto_hint.clone(),
                Switch::new("settings-update-auto")
                    .checked(self.settings.updates.auto_check)
                    .accessibility_label(strings.settings_update_auto.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.updates.auto_check = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_update_channel,
                &strings.settings_update_channel_hint,
                "channel",
                "stable",
                "rc",
                "nightly",
            ],
        ) {
            let channels = [
                (
                    "settings-channel-stable",
                    UpdateChannel::Stable,
                    &strings.settings_channel_stable,
                ),
                (
                    "settings-channel-rc",
                    UpdateChannel::Rc,
                    &strings.settings_channel_rc,
                ),
                (
                    "settings-channel-nightly",
                    UpdateChannel::Nightly,
                    &strings.settings_channel_nightly,
                ),
            ];
            let mut chips = h_flex().flex_wrap().gap(metrics::SPACE_2);
            for (id, channel, label) in channels {
                chips = chips.child(chip_button(
                    id,
                    label.clone(),
                    self.settings.updates.channel == channel,
                    tokens,
                    cx.listener(move |this, _, _, cx| {
                        this.settings.updates.channel = channel;
                        this.note_settings_changed(cx);
                    }),
                ));
            }
            upd_rows.push(l3_row(
                strings.settings_update_channel.clone(),
                strings.settings_update_channel_hint.clone(),
                chips.into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_update_route_title,
                &strings.settings_update_route_hint,
                &strings.settings_update_route_presets,
                &strings.settings_update_mirror_none,
                "mirror",
                "route",
                "acceleration",
                "github",
            ],
        ) {
            let current_route = self
                .settings
                .updates
                .mirror_or_proxy
                .as_deref()
                .and_then(|value| normalize_mirror_route(value).ok())
                .flatten();
            let mut presets = h_flex()
                .flex_wrap()
                .gap(metrics::SPACE_2)
                .child(chip_button(
                    "settings-update-route-direct",
                    strings.settings_update_mirror_none.clone(),
                    current_route.is_none(),
                    tokens,
                    cx.listener(|this, _, window, cx| {
                        this.settings.updates.mirror_or_proxy = None;
                        this.update_route_error = None;
                        this.update_route_input.update(cx, |input, cx| {
                            input.set_value("", window, cx);
                        });
                        this.note_settings_changed(cx);
                    }),
                ));
            let acceleration_routes = [
                (
                    "settings-update-route-gh-proxy-com",
                    UPDATE_ACCELERATION_PRESETS[0],
                ),
                (
                    "settings-update-route-gh-proxy-org",
                    UPDATE_ACCELERATION_PRESETS[1],
                ),
                (
                    "settings-update-route-ghfast",
                    UPDATE_ACCELERATION_PRESETS[2],
                ),
            ];
            for (id, preset) in acceleration_routes {
                let label = preset
                    .trim_start_matches("https://")
                    .trim_end_matches('/')
                    .to_string();
                presets = presets.child(chip_button(
                    id,
                    label,
                    current_route.as_deref() == Some(preset),
                    tokens,
                    cx.listener(move |this, _, window, cx| {
                        this.settings.updates.mirror_or_proxy = Some(preset.to_string());
                        this.update_route_error = None;
                        this.update_route_input.update(cx, |input, cx| {
                            input.set_value(preset, window, cx);
                        });
                        this.note_settings_changed(cx);
                    }),
                ));
            }

            let custom_route = h_flex()
                .w_full()
                .items_center()
                .gap(metrics::SPACE_2)
                .child(
                    div()
                        .id("settings-update-route-input")
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .child(icon_input(
                            &self.update_route_input,
                            strings.settings_update_route_title.clone(),
                            IconName::Globe,
                            tokens,
                        )),
                )
                .child(
                    action_button(
                        "settings-update-route-apply",
                        strings.settings_update_proxy_apply.clone(),
                        ActionTone::Secondary,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        let raw = this.update_route_input.read(cx).value().to_string();
                        match normalize_mirror_route(&raw) {
                            Ok(route) => {
                                let display = route.clone().unwrap_or_default();
                                this.settings.updates.mirror_or_proxy = route;
                                this.update_route_error = None;
                                this.update_route_input.update(cx, |input, cx| {
                                    input.set_value(display, window, cx);
                                });
                                this.note_settings_changed(cx);
                            }
                            Err(_) => {
                                this.update_route_error =
                                    Some(strings.settings_update_route_invalid.clone());
                                cx.notify();
                            }
                        }
                    })),
                );

            let mut route_controls = v_flex()
                .w_full()
                .gap(metrics::SPACE_3)
                .child(
                    v_flex()
                        .w_full()
                        .gap(metrics::SPACE_1)
                        .child(
                            div()
                                .text_size(metrics::FONT_XS)
                                .font_medium()
                                .text_color(tokens.text_muted)
                                .child(strings.settings_update_route_presets.clone()),
                        )
                        .child(presets),
                )
                .child(custom_route);
            if let Some(error) = &self.update_route_error {
                route_controls = route_controls.child(
                    div()
                        .id("settings-update-route-error")
                        .test_support()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.danger)
                        .child(error.clone()),
                );
            }

            upd_rows.push(l3_stacked_row(
                strings.settings_update_route_title.clone(),
                strings.settings_update_route_hint.clone(),
                route_controls.into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_update_network_proxy_title,
                &strings.settings_update_network_proxy_hint,
                &strings.settings_update_network_proxy_clear,
                "proxy",
                "http_proxy",
                "https_proxy",
                "http",
            ],
        ) {
            let proxy_input = h_flex()
                .w_full()
                .items_center()
                .gap(metrics::SPACE_2)
                .child(
                    div()
                        .id("settings-update-proxy-input")
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .child(icon_input(
                            &self.update_proxy_input,
                            strings.settings_update_network_proxy_title.clone(),
                            IconName::Globe,
                            tokens,
                        )),
                )
                .child(
                    action_button(
                        "settings-update-proxy-apply",
                        strings.settings_update_proxy_apply.clone(),
                        ActionTone::Secondary,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        let raw = this.update_proxy_input.read(cx).value().to_string();
                        match normalize_proxy_setting(&raw) {
                            Ok(proxy) => {
                                let display = proxy.clone().unwrap_or_default();
                                this.settings.updates.proxy = proxy;
                                this.update_proxy_error = None;
                                this.update_proxy_input.update(cx, |input, cx| {
                                    input.set_value(display, window, cx);
                                });
                                this.note_settings_changed(cx);
                            }
                            Err(_) => {
                                this.update_proxy_error =
                                    Some(strings.settings_update_network_proxy_invalid.clone());
                                cx.notify();
                            }
                        }
                    })),
                )
                .child(
                    action_button(
                        "settings-update-proxy-clear",
                        strings.settings_update_network_proxy_clear.clone(),
                        ActionTone::Quiet,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.settings.updates.proxy = None;
                        this.update_proxy_error = None;
                        this.update_proxy_input.update(cx, |input, cx| {
                            input.set_value("", window, cx);
                        });
                        this.note_settings_changed(cx);
                    })),
                );
            let mut proxy_controls = v_flex().w_full().gap(metrics::SPACE_2).child(proxy_input);
            if let Some(error) = &self.update_proxy_error {
                proxy_controls = proxy_controls.child(
                    div()
                        .id("settings-update-proxy-error")
                        .test_support()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.danger)
                        .child(error.clone()),
                );
            }
            upd_rows.push(l3_stacked_row(
                strings.settings_update_network_proxy_title.clone(),
                strings.settings_update_network_proxy_hint.clone(),
                proxy_controls.into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_update_check_title,
                &strings.settings_update_check_hint,
                &strings.settings_update_check_action,
                "check",
                "update",
                "minisign",
                "verify",
            ],
        ) {
            let mut check_block = v_flex().w_full().gap(metrics::SPACE_2).child(l3_row(
                strings.settings_update_check_title.clone(),
                strings.settings_update_check_hint.clone(),
                action_button(
                    "settings-check-updates",
                    if self.checking_updates {
                        strings.settings_update_checking.clone()
                    } else {
                        strings.settings_update_check_action.clone()
                    },
                    ActionTone::Secondary,
                )
                .disabled(self.checking_updates)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.checking_updates = true;
                    this.update_status = None;
                    cx.notify();
                    let actions = this.actions.clone();
                    let update_settings = this.settings.updates.clone();
                    let bg = cx
                        .background_executor()
                        .spawn(async move { actions.check_for_updates(&update_settings) });
                    this._flow_task = Some(cx.spawn(async move |this, cx| {
                        let res = bg.await;
                        let _ = this.update(cx, |view, cx| {
                            view.checking_updates = false;
                            view.update_status = Some(res);
                            cx.notify();
                        });
                    }));
                }))
                .into_any_element(),
                tokens,
            ));

            if let Some(status) = &self.update_status {
                let (tone, heading, body) = match status {
                    Ok(unis_core::UpdateCheckResult::UpToDate {
                        current_version,
                        channel,
                    }) => (
                        NoticeTone::Success,
                        strings.settings_update_check_title.clone(),
                        Strings::fill(
                            &strings.settings_update_uptodate,
                            &[
                                ("version", current_version),
                                ("channel", unis_core::channel_slug(*channel)),
                            ],
                        ),
                    ),
                    Ok(unis_core::UpdateCheckResult::UpdateAvailable { manifest, .. }) => (
                        NoticeTone::Info,
                        Strings::fill(
                            &strings.settings_update_available,
                            &[("version", &manifest.version)],
                        ),
                        manifest.release_notes.clone(),
                    ),
                    Err(detail) => (
                        NoticeTone::Warning,
                        strings.settings_update_check_title.clone(),
                        Strings::fill(&strings.settings_update_failed, &[("detail", detail)]),
                    ),
                };
                check_block = check_block.child(
                    div()
                        .id("settings-update-result")
                        .test_support()
                        .w_full()
                        .px(metrics::SPACE_4)
                        .pb(metrics::SPACE_3)
                        .child(notice_panel(tone, heading, body, tokens)),
                );
            }
            upd_rows.push(check_block.into_any_element());
        }
        l2_card_group(strings.settings_group_updates.clone(), upd_rows, tokens)
    }

    fn render_diagnostics_category(
        &self,
        query: &str,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut groups = Vec::new();
        let mut diag_rows = Vec::new();
        if matches_query(
            query,
            &[
                &strings.settings_log_level,
                &strings.settings_log_level_hint,
                "log",
                "diagnostics",
                "debug",
            ],
        ) {
            let levels = [
                (
                    "settings-log-error",
                    DiagnosticLogLevel::Error,
                    &strings.settings_log_error,
                ),
                (
                    "settings-log-warn",
                    DiagnosticLogLevel::Warn,
                    &strings.settings_log_warn,
                ),
                (
                    "settings-log-info",
                    DiagnosticLogLevel::Info,
                    &strings.settings_log_info,
                ),
                (
                    "settings-log-debug",
                    DiagnosticLogLevel::Debug,
                    &strings.settings_log_debug,
                ),
            ];
            let mut chips = h_flex().flex_wrap().gap(metrics::SPACE_2);
            for (id, level, label) in levels {
                chips = chips.child(chip_button(
                    id,
                    label.clone(),
                    self.settings.diagnostics.log_level == level,
                    tokens,
                    cx.listener(move |this, _, _, cx| {
                        this.settings.diagnostics.log_level = level;
                        this.actions.update_diagnostic_log_level(level);
                        this.note_settings_changed(cx);
                    }),
                ));
            }
            diag_rows.push(l3_row(
                strings.settings_log_level.clone(),
                strings.settings_log_level_hint.clone(),
                chips.into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_redact_reports,
                &strings.settings_redact_reports_hint,
                "redact",
                "privacy",
                "report",
            ],
        ) {
            diag_rows.push(l3_row(
                strings.settings_redact_reports.clone(),
                strings.settings_redact_reports_hint.clone(),
                Switch::new("settings-redact-reports")
                    .checked(self.settings.diagnostics.redact_paths_in_reports)
                    .accessibility_label(strings.settings_redact_reports.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.diagnostics.redact_paths_in_reports = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_force_warp,
                &strings.settings_force_warp_hint,
                "warp",
                "gpu",
                "software",
                "render",
            ],
        ) {
            diag_rows.push(l3_row(
                strings.settings_force_warp.clone(),
                strings.settings_force_warp_hint.clone(),
                Switch::new("settings-force-warp")
                    .checked(self.settings.diagnostics.force_software_rendering)
                    .accessibility_label(strings.settings_force_warp.clone())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.settings.diagnostics.force_software_rendering = *checked;
                        this.note_settings_changed(cx);
                    }))
                    .into_any_element(),
                tokens,
            ));
        }
        if matches_query(
            query,
            &[
                &strings.settings_diag_report_title,
                &strings.settings_diag_report_hint,
                &strings.settings_diag_generate,
                "report",
                "problem",
                "bug",
                "issue",
                "diagnostics",
            ],
        ) {
            let has_preview = self.diagnostic_preview.is_some();
            let controls = h_flex()
                .flex_wrap()
                .gap(metrics::SPACE_2)
                .child(
                    action_button(
                        "settings-diag-generate",
                        strings.settings_diag_generate.clone(),
                        ActionTone::Secondary,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        let bounds = window.bounds();
                        let scale = window.scale_factor();
                        let summary = format!(
                            "{}x{} @ {:.0}%",
                            f32::from(bounds.size.width).round() as u32,
                            f32::from(bounds.size.height).round() as u32,
                            scale * 100.0
                        );
                        let report = this
                            .actions
                            .compose_diagnostic_report(&this.settings, &summary);
                        this.diagnostic_preview = Some(report);
                        cx.notify();
                    })),
                )
                .when(has_preview, |this| {
                    this.child(
                        action_button(
                            "settings-diag-copy",
                            strings.settings_diag_copy.clone(),
                            ActionTone::Secondary,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(report) = &this.diagnostic_preview {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    report.markdown.clone(),
                                ));
                            }
                        })),
                    )
                    .child(
                        action_button(
                            "settings-diag-save",
                            strings.settings_diag_save.clone(),
                            ActionTone::Secondary,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let Some(report) = this.diagnostic_preview.clone() else {
                                return;
                            };
                            let actions = this.actions.clone();
                            let background = cx
                                .background_executor()
                                .spawn(async move { actions.save_diagnostic_report(&report) });
                            this._flow_task = Some(cx.spawn(async move |this, cx| {
                                let result = background.await;
                                let _ = this.update(cx, |view, cx| {
                                    let strings = view.locale.strings();
                                    view.modal = Some(match result {
                                        Ok(path) => Modal::Notice {
                                            tone: NoticeTone::Success,
                                            title: strings.settings_diag_saved_title.clone(),
                                            body: Strings::fill(
                                                &strings.settings_diag_saved_body,
                                                &[("path", &path.display().to_string())],
                                            ),
                                            show_backups: false,
                                        },
                                        Err(detail) => Modal::Notice {
                                            tone: NoticeTone::Error,
                                            title: strings.settings_diag_save_failed_title.clone(),
                                            body: Strings::fill(
                                                &strings.settings_diag_save_failed_body,
                                                &[("detail", &detail)],
                                            ),
                                            show_backups: false,
                                        },
                                    });
                                    cx.notify();
                                });
                            }));
                        })),
                    )
                })
                .into_any_element();

            let mut composer = v_flex()
                .w_full()
                .gap(metrics::SPACE_2)
                .child(l3_stacked_row(
                    strings.settings_diag_report_title.clone(),
                    strings.settings_diag_report_hint.clone(),
                    controls,
                    tokens,
                ));

            if let Some(report) = &self.diagnostic_preview {
                composer = composer.child(
                    v_flex()
                        .w_full()
                        .px(metrics::SPACE_4)
                        .pb(metrics::SPACE_3)
                        .gap(metrics::SPACE_2)
                        .child(
                            div()
                                .id("settings-diag-preview")
                                .test_support()
                                .w_full()
                                .max_h(px(220.))
                                .overflow_y_scroll()
                                .rounded(metrics::RADIUS_MD)
                                .bg(tokens.muted)
                                .p(metrics::SPACE_3)
                                .text_size(metrics::FONT_XS)
                                .font_family("Consolas")
                                .text_color(tokens.text)
                                .child(report.markdown.clone()),
                        )
                        .child(
                            div()
                                .text_size(metrics::FONT_XS)
                                .font_family("Consolas")
                                .text_color(tokens.accent_text)
                                .child(Strings::fill(
                                    &strings.settings_diag_issue_hint,
                                    &[("url", &report.github_issue_url)],
                                )),
                        ),
                );
            }
            diag_rows.push(composer.into_any_element());
        }
        if let Some(card) = l2_card_group(
            strings.settings_group_diagnostics.clone(),
            diag_rows,
            tokens,
        ) {
            groups.push(card);
        }

        groups
    }

    fn render_about_category(
        &self,
        query: &str,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut groups = Vec::new();
        let about_matches = matches_query(
            query,
            &[
                &strings.settings_cat_about,
                &strings.settings_about_tagline,
                &strings.settings_about_whats_new,
                &strings.settings_about_licenses,
                &strings.settings_about_remove_title,
                "about",
                "version",
                "license",
                "agpl",
                "changelog",
                "remove",
                "self-uninstall",
            ],
        );
        if !about_matches {
            return self
                .render_update_settings(query, strings, tokens, cx)
                .into_iter()
                .collect();
        }

        // Hero card
        let version_text = Strings::fill(
            &strings.settings_about_version,
            &[("version", &build_info::display_version())],
        );
        let channel_text = Strings::fill(
            &strings.settings_about_channel,
            &[("channel", build_info::CHANNEL), ("arch", build_info::ARCH)],
        );
        let official_text = Strings::fill(
            &strings.settings_about_official,
            &[(
                "url",
                &format!("https://github.com/{}", build_info::RELEASES_REPO),
            )],
        );

        groups.push(
            v_flex()
                .id("settings-about-hero")
                .test_support()
                .w_full()
                .gap(metrics::SPACE_2)
                .rounded(metrics::RADIUS_LG)
                .border_1()
                .border_color(tokens.border)
                .bg(tokens.raised)
                .p(metrics::SPACE_4)
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap(metrics::SPACE_3)
                        .child(
                            v_flex()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(metrics::FONT_XL)
                                        .font_bold()
                                        .text_color(tokens.text)
                                        .child("unis"),
                                )
                                .child(
                                    div()
                                        .text_size(metrics::FONT_SM)
                                        .text_color(tokens.text_muted)
                                        .child(strings.settings_about_tagline.clone()),
                                ),
                        )
                        .child(
                            div()
                                .rounded(metrics::RADIUS_MD)
                                .bg(tokens.accent_subtle)
                                .px(metrics::SPACE_3)
                                .py(metrics::SPACE_1)
                                .text_size(metrics::FONT_SM)
                                .font_semibold()
                                .text_color(tokens.accent_text)
                                .child(version_text),
                        ),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(metrics::SPACE_4)
                        .pt(metrics::SPACE_1)
                        .child(
                            div()
                                .text_size(metrics::FONT_XS)
                                .text_color(tokens.text_muted)
                                .child(channel_text),
                        )
                        .child(
                            div()
                                .text_size(metrics::FONT_XS)
                                .text_color(tokens.text_muted)
                                .child(strings.settings_about_license.clone()),
                        ),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .font_family("Consolas")
                        .text_color(tokens.accent_text)
                        .child(official_text),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_XS)
                        .text_color(tokens.text_muted)
                        .child(strings.settings_about_trust_note.clone()),
                )
                .into_any_element(),
        );

        if let Some(card) = self.render_update_settings(query, strings, tokens, cx) {
            groups.push(card);
        }

        // Collapsible release notes & licenses
        let mut info_rows = Vec::new();
        info_rows.push(
            v_flex()
                .w_full()
                .child(about_disclosure_row(
                    "settings-about-whats-new",
                    IconName::ScrollText,
                    strings.settings_about_whats_new.clone(),
                    strings.settings_about_whats_new_hint.clone(),
                    self.about_whats_new_open,
                    tokens,
                    cx.listener(|this, _, _, cx| {
                        this.about_whats_new_open = !this.about_whats_new_open;
                        cx.notify();
                    }),
                ))
                .when(self.about_whats_new_open, |this| {
                    this.child(theme::with_entrance(
                        div()
                            .w_full()
                            .px(metrics::SPACE_4)
                            .pb(metrics::SPACE_4)
                            .child(
                                div()
                                    .id("settings-about-changelog-body")
                                    .test_support()
                                    .w_full()
                                    .max_h(px(220.))
                                    .overflow_y_scroll()
                                    .rounded(metrics::RADIUS_MD)
                                    .bg(tokens.muted)
                                    .p(metrics::SPACE_3)
                                    .child(crate::changelog::render_markdown(CHANGELOG_MD, tokens)),
                            ),
                        "settings-about-changelog-entrance",
                        cx,
                        theme::MOTION_FAST,
                        px(4.),
                    ))
                })
                .into_any_element(),
        );

        info_rows.push(
            v_flex()
                .w_full()
                .child(about_disclosure_row(
                    "settings-about-licenses",
                    IconName::Scale,
                    strings.settings_about_licenses.clone(),
                    strings.settings_about_licenses_hint.clone(),
                    self.about_licenses_open,
                    tokens,
                    cx.listener(|this, _, _, cx| {
                        this.about_licenses_open = !this.about_licenses_open;
                        cx.notify();
                    }),
                ))
                .when(self.about_licenses_open, |this| {
                    this.child(theme::with_entrance(
                        div()
                            .w_full()
                            .px(metrics::SPACE_4)
                            .pb(metrics::SPACE_4)
                            .child(
                                div()
                                    .id("settings-about-licenses-body")
                                    .test_support()
                                    .w_full()
                                    .max_h(px(220.))
                                    .overflow_y_scroll()
                                    .rounded(metrics::RADIUS_MD)
                                    .bg(tokens.muted)
                                    .p(metrics::SPACE_3)
                                    .child(
                                        v_flex()
                                            .w_full()
                                            .gap(metrics::SPACE_3)
                                            .child(crate::changelog::render_markdown(
                                                THIRD_PARTY_LICENSES_MD,
                                                tokens,
                                            ))
                                            .child(div().w_full().h(px(1.)).bg(tokens.border))
                                            .child(
                                                div()
                                                    .w_full()
                                                    .font_family("Consolas")
                                                    .text_size(metrics::FONT_XS)
                                                    .text_color(tokens.text_muted)
                                                    .child(
                                                        LICENSE_TEXT
                                                            .lines()
                                                            .take(32)
                                                            .collect::<Vec<_>>()
                                                            .join("\n"),
                                                    ),
                                            ),
                                    ),
                            ),
                        "settings-about-licenses-entrance",
                        cx,
                        theme::MOTION_FAST,
                        px(4.),
                    ))
                })
                .into_any_element(),
        );

        if let Some(card) =
            l2_card_group(strings.settings_group_about_info.clone(), info_rows, tokens)
        {
            groups.push(card);
        }

        // Self-uninstall card
        let remove_row = l3_row(
            strings.settings_about_remove_title.clone(),
            strings.settings_about_remove_hint.clone(),
            action_button(
                "settings-self-uninstall",
                strings.settings_about_remove_action.clone(),
                ActionTone::Danger,
            )
            .disabled(self.tasks.active().is_some())
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_self_uninstall_confirm(window, cx);
            }))
            .into_any_element(),
            tokens,
        );
        if let Some(card) = l2_card_group(
            strings.settings_about_remove_group.clone(),
            vec![remove_row],
            tokens,
        ) {
            groups.push(card);
        }

        groups
    }

    pub(crate) fn open_self_uninstall_confirm(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tasks.active().is_some() {
            return;
        }
        let installed = self.actions.has_installed_uninstaller();
        self.modal = Some(Modal::SelfUninstallConfirm { installed });
        self.modal_focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn confirm_self_uninstall(&mut self, cx: &mut Context<Self>) {
        let Some(Modal::SelfUninstallConfirm { .. }) = self.modal.take() else {
            return;
        };
        let actions = self.actions.clone();
        let strings = self.locale.strings();
        self.modal = Some(Modal::Busy {
            title: strings.self_uninstall_confirm_title.clone(),
            message: strings.settings_about_remove_hint.clone(),
        });
        cx.notify();

        let background = cx
            .background_executor()
            .spawn(async move { actions.perform_self_uninstall() });
        self._flow_task = Some(cx.spawn(async move |this, cx| {
            let result = background.await;
            let _ = this.update(cx, |view, cx| {
                let strings = view.locale.strings();
                view.modal = Some(match result {
                    Ok(launched_installer) => Modal::Notice {
                        tone: NoticeTone::Success,
                        title: strings.self_uninstall_done_title.clone(),
                        body: if launched_installer {
                            strings.self_uninstall_done_installed.clone()
                        } else {
                            strings.self_uninstall_done_portable.clone()
                        },
                        show_backups: !launched_installer,
                    },
                    Err(detail) => Modal::Notice {
                        tone: NoticeTone::Error,
                        title: strings.self_uninstall_failed_title.clone(),
                        body: Strings::fill(
                            &strings.self_uninstall_failed_body,
                            &[("detail", &detail)],
                        ),
                        show_backups: false,
                    },
                });
                cx.notify();
            });
        }));
    }

    pub(crate) fn render_self_uninstall_confirm(
        &self,
        installed: bool,
        strings: &'static Strings,
        tokens: &theme::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = if installed {
            strings.self_uninstall_confirm_installed.clone()
        } else {
            strings.self_uninstall_confirm_portable.clone()
        };
        v_flex()
            .w_full()
            .gap(metrics::SPACE_4)
            .child(
                div()
                    .text_size(metrics::FONT_LG)
                    .font_semibold()
                    .text_color(tokens.text)
                    .child(strings.self_uninstall_confirm_title.clone()),
            )
            .child(notice_panel(
                NoticeTone::Warning,
                strings.settings_about_remove_title.clone(),
                body,
                tokens,
            ))
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap(metrics::SPACE_2)
                    .child(
                        action_button(
                            "self-uninstall-cancel",
                            strings.uninstall_cancel.clone(),
                            ActionTone::Secondary,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss_modal(window, cx);
                        })),
                    )
                    .child(
                        action_button(
                            "self-uninstall-confirm",
                            strings.self_uninstall_confirm_action.clone(),
                            ActionTone::Danger,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_self_uninstall(cx);
                        })),
                    ),
            )
            .into_any_element()
    }
}
