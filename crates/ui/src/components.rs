//! Shared presentation pieces and controls used across views.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    progress::Progress,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::*;

use crate::task::NoticeTone;
use crate::theme::{self, metrics};

/// Primary, secondary, quiet, warning, and destructive button hierarchy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionTone {
    Primary,
    Secondary,
    Quiet,
    Warning,
    Danger,
}

/// A standard small action button; views use this instead of picking variants ad hoc.
pub fn action_button(id: &'static str, label: impl Into<SharedString>, tone: ActionTone) -> Button {
    let button = Button::new(id).small().label(label.into());
    match tone {
        ActionTone::Primary => button.primary(),
        ActionTone::Secondary => button.secondary(),
        ActionTone::Quiet => button.ghost(),
        ActionTone::Warning => button.warning(),
        ActionTone::Danger => button.danger(),
    }
}

/// Shared framed text field used for search and compact settings inputs.
pub fn icon_input(
    input: &Entity<InputState>,
    aria_label: impl Into<SharedString>,
    icon: IconName,
    tokens: &theme::Tokens,
) -> Input {
    Input::new(input)
        .small()
        .cleanable(true)
        .aria_label(aria_label)
        .prefix(
            Icon::new(icon)
                .with_size(metrics::ICON_SM)
                .text_color(tokens.text_muted),
        )
        .rounded(metrics::RADIUS_MD)
        .bg(tokens.raised)
        .border_color(tokens.border)
}

/// Search field with the shared rounded frame and leading search affordance.
pub fn search_input(
    input: &Entity<InputState>,
    aria_label: impl Into<SharedString>,
    tokens: &theme::Tokens,
) -> Input {
    icon_input(input, aria_label, IconName::Search, tokens)
}

/// Shared loading indicator; the toolkit stops its rotation under reduced
/// motion, leaving a clear static activity icon next to the task copy.
pub fn loading_spinner(size: Pixels, color: Hsla) -> Spinner {
    Spinner::new().with_size(size).color(color)
}

/// Centered loading state with an animated indicator.
pub fn loading_state_view(
    color: Hsla,
    tokens: &theme::Tokens,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
) -> Div {
    v_flex()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .gap(metrics::SPACE_2)
        .px(metrics::SPACE_6)
        .child(loading_spinner(metrics::ICON_XL, color))
        .child(
            div()
                .text_size(metrics::FONT_LG)
                .font_semibold()
                .child(title.into()),
        )
        .child(
            div()
                .max_w(px(440.))
                .text_center()
                .text_size(metrics::FONT_MD)
                .text_color(tokens.text_muted)
                .child(body.into()),
        )
}

/// Icon used for a notice or outcome tone, together with its semantic color.
pub fn notice_presentation(tone: NoticeTone, tokens: &theme::Tokens) -> (IconName, Hsla) {
    match tone {
        NoticeTone::Info => (IconName::Info, tokens.accent),
        NoticeTone::Success => (IconName::CircleCheck, tokens.success),
        NoticeTone::Warning => (IconName::TriangleAlert, tokens.warning),
        NoticeTone::Error => (IconName::OctagonAlert, tokens.danger),
    }
}

/// Tone-aware title and body used for inline notices and task outcomes.
pub fn notice_panel(
    tone: NoticeTone,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    tokens: &theme::Tokens,
) -> impl IntoElement {
    let (icon, color) = notice_presentation(tone, tokens);
    h_flex()
        .items_start()
        .gap(metrics::SPACE_3)
        .w_full()
        .min_w_0()
        .child(
            Icon::new(icon)
                .with_size(metrics::ICON_MD)
                .flex_shrink_0()
                .text_color(color),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(metrics::SPACE_1)
                .child(
                    div()
                        .text_size(metrics::FONT_LG)
                        .font_semibold()
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_SM)
                        .text_color(tokens.text_muted)
                        .child(body.into()),
                ),
        )
}

/// Centered full-area state used for empty, loading, error, and permission views.
pub fn state_view(
    icon: IconName,
    color: Hsla,
    tokens: &theme::Tokens,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
) -> Div {
    v_flex()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .gap(metrics::SPACE_2)
        .px(metrics::SPACE_6)
        .child(state_icon(icon, color, metrics::ICON_XL))
        .child(
            div()
                .text_size(metrics::FONT_LG)
                .font_semibold()
                .child(title.into()),
        )
        .child(
            div()
                .max_w(px(440.))
                .text_center()
                .text_size(metrics::FONT_MD)
                .text_color(tokens.text_muted)
                .child(body.into()),
        )
}

/// Disclosure control for content that stays hidden until the user asks for it.
pub fn disclosure_toggle(
    id: &'static str,
    label: impl Into<SharedString>,
    expanded: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    Button::new(id)
        .ghost()
        .xsmall()
        .icon(if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        })
        .label(label.into())
        .on_click(on_toggle)
}

/// Determinate progress bar with a readable name.
pub fn progress_meter(
    id: &'static str,
    percent: f32,
    color: Hsla,
    label: impl Into<SharedString>,
) -> Progress {
    Progress::new(id)
        .small()
        .w_full()
        .color(color)
        .value(percent.clamp(0., 100.))
        .accessibility_label(label.into())
}

/// Indeterminate progress bar for scans whose total is not known in advance.
pub fn indeterminate_progress_meter(
    id: &'static str,
    color: Hsla,
    label: impl Into<SharedString>,
) -> Progress {
    Progress::new(id)
        .small()
        .w_full()
        .color(color)
        .loading(true)
        .accessibility_label(label.into())
}

/// Quiet single-line fact under a task's main phase.
pub fn fact_line(
    id: &'static str,
    text: impl Into<SharedString>,
    tokens: &theme::Tokens,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .text_size(metrics::FONT_SM)
        .text_color(tokens.text_muted)
        .child(text.into())
}

/// Application icon tile showing the decoded icon or an avatar fallback.
pub fn app_icon(name: &str, icon: Option<&Arc<RenderImage>>, size: Pixels, cx: &App) -> AnyElement {
    let Some(icon) = icon else {
        return app_avatar(name, size, cx).into_any_element();
    };
    div()
        .size(size)
        .flex_shrink_0()
        .rounded(metrics::RADIUS_MD)
        .overflow_hidden()
        .child(img(icon.clone()).size_full().object_fit(ObjectFit::Contain))
        .into_any_element()
}

/// Rounded tile with the application's first letter until real icons are loaded.
pub fn app_avatar(name: &str, size: Pixels, cx: &App) -> impl IntoElement {
    let tokens = theme::tokens(cx);
    let initial = name
        .chars()
        .find(|character| !character.is_whitespace())
        .and_then(|character| character.to_uppercase().next())
        .unwrap_or('?');
    let font_size = if size >= metrics::AVATAR_LG {
        metrics::FONT_XL
    } else {
        metrics::FONT_SM
    };
    div()
        .size(size)
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(metrics::RADIUS_MD)
        .bg(tokens.muted)
        .text_color(tokens.text)
        .text_size(font_size)
        .font_semibold()
        .child(initial.to_string())
}

/// Compact rounded label used for scope, source, and system flags.
pub fn pill(
    label: impl Into<SharedString>,
    background: Hsla,
    foreground: Hsla,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .rounded(metrics::RADIUS_PILL)
        .bg(background)
        .text_color(foreground)
        .px(metrics::SPACE_2)
        .py(px(2.))
        .text_size(metrics::FONT_XS)
        .child(label.into())
}

/// Icon-sized badge for an application flag.
pub fn flag_badge(
    label: impl Into<SharedString>,
    color: Hsla,
    background: Hsla,
) -> impl IntoElement {
    pill(label, background, color)
}

/// Section heading inside a pane.
pub fn pane_heading(label: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let tokens = theme::tokens(cx);
    div()
        .text_size(metrics::FONT_XS)
        .text_color(tokens.text_muted)
        .font_semibold()
        .child(label.into())
}

/// Muted technical icon used by empty and error states.
pub fn state_icon(icon: IconName, color: Hsla, size: Pixels) -> impl IntoElement {
    Icon::new(icon).with_size(size).text_color(color)
}
