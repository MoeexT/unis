//! Small presentation pieces shared across views.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::*;

use crate::theme::{self, metrics};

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
