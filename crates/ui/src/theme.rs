//! Semantic theme tokens and layout metrics used by the unis interface.

use gpui_kit::component::{ActiveTheme as _, Theme};
use gpui_kit::*;

/// Semantic colors for unis surfaces, independent of the active GPUI theme.
#[derive(Debug, Clone, Copy)]
pub struct Tokens {
    pub background: Hsla,
    pub surface: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub accent_foreground: Hsla,
    pub accent_subtle: Hsla,
    pub danger: Hsla,
    pub warning: Hsla,
    pub success: Hsla,
    pub muted: Hsla,
    pub hover: Hsla,
    pub selection: Hsla,
    pub badge: Hsla,
    pub overlay: Hsla,
}

impl Tokens {
    pub fn from_theme(theme: &Theme) -> Self {
        Self {
            background: theme.background,
            surface: theme.background,
            border: theme.border,
            text: theme.foreground,
            text_muted: theme.muted_foreground,
            accent: theme.primary,
            accent_foreground: theme.primary_foreground,
            accent_subtle: theme.accent,
            danger: theme.danger,
            warning: theme.warning,
            success: theme.success,
            muted: theme.muted,
            hover: theme.list_hover,
            selection: theme.list_active,
            badge: theme.secondary,
            overlay: hsla(0., 0., 0., 0.38),
        }
    }
}

/// Current semantic tokens for the application.
pub fn tokens(cx: &App) -> Tokens {
    Tokens::from_theme(cx.theme())
}

/// Shared spacing, typography, and sizing metrics.
pub mod metrics {
    use gpui_kit::*;
    use unis_core::{
        INSTALL_DATE_COLUMN_DEFAULT_WIDTH, INSTALL_DATE_COLUMN_MAX_WIDTH,
        INSTALL_DATE_COLUMN_MIN_WIDTH, NAME_COLUMN_DEFAULT_WIDTH, NAME_COLUMN_MAX_WIDTH,
        NAME_COLUMN_MIN_WIDTH, PUBLISHER_COLUMN_DEFAULT_WIDTH, PUBLISHER_COLUMN_MAX_WIDTH,
        PUBLISHER_COLUMN_MIN_WIDTH, SIZE_COLUMN_DEFAULT_WIDTH, SIZE_COLUMN_MAX_WIDTH,
        SIZE_COLUMN_MIN_WIDTH, VERSION_COLUMN_DEFAULT_WIDTH, VERSION_COLUMN_MAX_WIDTH,
        VERSION_COLUMN_MIN_WIDTH,
    };

    pub const SPACE_1: Pixels = px(4.);
    pub const SPACE_2: Pixels = px(8.);
    pub const SPACE_3: Pixels = px(12.);
    pub const SPACE_4: Pixels = px(16.);
    pub const SPACE_5: Pixels = px(20.);
    pub const SPACE_6: Pixels = px(24.);

    pub const RADIUS_SM: Pixels = px(4.);
    pub const RADIUS_MD: Pixels = px(6.);
    pub const RADIUS_LG: Pixels = px(10.);
    pub const RADIUS_PILL: Pixels = px(999.);

    pub const FONT_XS: Pixels = px(11.);
    pub const FONT_SM: Pixels = px(12.);
    pub const FONT_MD: Pixels = px(13.);
    pub const FONT_LG: Pixels = px(15.);
    pub const FONT_XL: Pixels = px(18.);
    pub const FONT_2XL: Pixels = px(22.);

    pub const ICON_SM: Pixels = px(14.);
    pub const ICON_MD: Pixels = px(16.);
    pub const ICON_LG: Pixels = px(28.);
    pub const ICON_XL: Pixels = px(36.);

    pub const AVATAR_SM: Pixels = px(24.);
    pub const AVATAR_LG: Pixels = px(44.);

    pub const TOOLBAR_HEIGHT: Pixels = px(52.);
    pub const TABLE_HEADER_HEIGHT: Pixels = px(34.);
    pub const DETAILS_WIDTH: Pixels = px(312.);
    pub const STATUS_BAR_HEIGHT: Pixels = px(28.);
    pub const TASK_DOCK_HEIGHT: Pixels = px(176.);
    pub const TASK_STRIP_HEIGHT: Pixels = px(44.);
    pub const REVIEW_STRIP_HEIGHT: Pixels = px(44.);
    pub const SEARCH_WIDTH: Pixels = px(340.);
    pub const SEARCH_MIN_WIDTH: Pixels = px(180.);

    pub const COL_NAME: Pixels = px(NAME_COLUMN_DEFAULT_WIDTH as f32);
    pub const COL_PUBLISHER: Pixels = px(PUBLISHER_COLUMN_DEFAULT_WIDTH as f32);
    pub const COL_VERSION: Pixels = px(VERSION_COLUMN_DEFAULT_WIDTH as f32);
    pub const COL_SIZE: Pixels = px(SIZE_COLUMN_DEFAULT_WIDTH as f32);
    pub const COL_INSTALL_DATE: Pixels = px(INSTALL_DATE_COLUMN_DEFAULT_WIDTH as f32);
    pub const COL_NAME_MIN: Pixels = px(NAME_COLUMN_MIN_WIDTH as f32);
    pub const COL_PUBLISHER_MIN: Pixels = px(PUBLISHER_COLUMN_MIN_WIDTH as f32);
    pub const COL_VERSION_MIN: Pixels = px(VERSION_COLUMN_MIN_WIDTH as f32);
    pub const COL_SIZE_MIN: Pixels = px(SIZE_COLUMN_MIN_WIDTH as f32);
    pub const COL_INSTALL_DATE_MIN: Pixels = px(INSTALL_DATE_COLUMN_MIN_WIDTH as f32);
    pub const COL_NAME_MAX: Pixels = px(NAME_COLUMN_MAX_WIDTH as f32);
    pub const COL_PUBLISHER_MAX: Pixels = px(PUBLISHER_COLUMN_MAX_WIDTH as f32);
    pub const COL_VERSION_MAX: Pixels = px(VERSION_COLUMN_MAX_WIDTH as f32);
    pub const COL_SIZE_MAX: Pixels = px(SIZE_COLUMN_MAX_WIDTH as f32);
    pub const COL_INSTALL_DATE_MAX: Pixels = px(INSTALL_DATE_COLUMN_MAX_WIDTH as f32);
}
