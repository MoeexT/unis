//! Semantic theme tokens and layout metrics used by the unis interface.

use std::time::{Duration, Instant};

use gpui_kit::component::{ActiveTheme as _, Theme};
use gpui_kit::component::{MotionTokens, ThemeMode};
use gpui_kit::*;
use unis_core::{
    ColorHex, EffectiveMotion, EffectiveWindowMaterial, Palette, ResolvedAppearance, Rgb,
    SurfacePattern, ThemePreference,
};

/// Windows 10+ ships Segoe UI for Latin text; DirectWrite falls back to the
/// installed CJK face for Chinese characters. Naming it explicitly keeps the
/// interface from inheriting an arbitrary icon-title font chosen in Windows.
pub const UI_FONT_FAMILY: &str = "Segoe UI";

/// Opacity of tinted page surfaces over a real Mica or Acrylic backdrop. High
/// enough to keep text contrast well above 4.5:1 over any wallpaper, while
/// still letting the material and the base tone interact.
const GLASS_SURFACE_ALPHA: f32 = 0.82;
const GLASS_BACKGROUND_ALPHA: f32 = 0.72;

/// Semantic colors for unis surfaces, independent of the active GPUI theme.
#[derive(Debug, Clone, Copy)]
pub struct Tokens {
    pub background: Hsla,
    pub surface: Hsla,
    pub raised: Hsla,
    /// Window chrome (title bar, toolbar, status bar). Transparent only when a
    /// real platform backdrop is active, so Mica is never simulated by a
    /// translucent block on an opaque window.
    pub chrome: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_pressed: Hsla,
    pub accent_foreground: Hsla,
    pub accent_subtle: Hsla,
    pub accent_text: Hsla,
    pub focus: Hsla,
    pub danger: Hsla,
    pub danger_foreground: Hsla,
    pub danger_subtle: Hsla,
    pub warning: Hsla,
    pub warning_foreground: Hsla,
    pub warning_subtle: Hsla,
    pub success: Hsla,
    pub success_foreground: Hsla,
    pub success_subtle: Hsla,
    pub muted: Hsla,
    pub hover: Hsla,
    pub selection: Hsla,
    pub selection_foreground: Hsla,
    pub badge: Hsla,
    pub overlay: Hsla,
    pub shadow: Hsla,
    /// Transparent placeholder that keeps selected and focused geometry stable.
    pub clear: Hsla,
}

impl Tokens {
    pub fn from_theme(theme: &Theme) -> Self {
        Self {
            background: theme.background,
            surface: theme.sidebar,
            raised: theme.popover,
            chrome: theme.title_bar,
            border: theme.border,
            text: theme.foreground,
            text_muted: theme.muted_foreground,
            accent: theme.primary,
            accent_hover: theme.primary_hover,
            accent_pressed: theme.primary_active,
            accent_foreground: theme.primary_foreground,
            accent_subtle: theme.accent,
            accent_text: theme.link,
            focus: theme.ring,
            danger: theme.danger,
            danger_foreground: theme.danger_foreground,
            danger_subtle: theme.background,
            warning: theme.warning,
            warning_foreground: theme.warning_foreground,
            warning_subtle: theme.muted,
            success: theme.success,
            success_foreground: theme.success_foreground,
            success_subtle: theme.muted,
            muted: theme.muted,
            hover: theme.list_hover,
            selection: theme.list_active,
            selection_foreground: theme.foreground,
            badge: theme.secondary,
            overlay: theme.overlay,
            shadow: hsla(0., 0., 0., 0.2),
            clear: hsla(0., 0., 0., 0.),
        }
    }

    fn from_palette(palette: Palette) -> Self {
        let border = with_alpha(palette.border, 0.28);
        let shadow_alpha = if palette.background.r < 128 && palette.background.g < 128 {
            0.55
        } else {
            0.18
        };
        Self {
            background: color(palette.background),
            surface: color(palette.surface),
            raised: color(palette.raised),
            chrome: color(palette.surface),
            border,
            text: color(palette.text),
            text_muted: color(palette.text_muted),
            accent: color(palette.accent),
            accent_hover: color(palette.accent_hover),
            accent_pressed: color(palette.accent_pressed),
            accent_foreground: color(palette.accent_foreground),
            accent_subtle: color(palette.accent_subtle),
            accent_text: color(palette.accent_text),
            focus: color(palette.focus),
            danger: color(palette.danger),
            danger_foreground: color(palette.danger_foreground),
            danger_subtle: color(palette.danger_subtle),
            warning: color(palette.warning),
            warning_foreground: color(palette.warning_foreground),
            warning_subtle: color(palette.warning_subtle),
            success: color(palette.success),
            success_foreground: color(palette.success_foreground),
            success_subtle: color(palette.success_subtle),
            muted: color(palette.muted),
            hover: color(palette.hover),
            selection: color(palette.selection),
            selection_foreground: color(palette.selection_foreground),
            badge: color(palette.muted),
            overlay: with_alpha(palette.overlay, 0.38),
            shadow: hsla(0., 0., 0., shadow_alpha),
            clear: hsla(0., 0., 0., 0.),
        }
    }
}

struct ActiveUnisAppearance(ResolvedAppearance);

impl Global for ActiveUnisAppearance {}

/// Current semantic tokens for the application.
pub fn tokens(cx: &App) -> Tokens {
    cx.try_global::<ActiveUnisAppearance>()
        .map(|appearance| {
            let mut tokens = Tokens::from_palette(appearance.0.palette);
            if appearance.0.high_contrast {
                tokens.border = color(appearance.0.palette.border);
                tokens.shadow = hsla(0., 0., 0., 0.);
            }
            if appearance.0.material.is_translucent() {
                tokens.chrome = hsla(0., 0., 0., 0.);
            }
            tokens
        })
        .unwrap_or_else(|| Tokens::from_theme(cx.theme()))
}

/// Elevation for a dialog surface. The shadow moves with the card as one
/// painted layer; high contrast removes it instead of relying on depth.
pub fn modal_shadow(tokens: &Tokens) -> Vec<BoxShadow> {
    if tokens.shadow.a <= 0. {
        return Vec::new();
    }
    vec![
        BoxShadow {
            color: tokens.shadow,
            offset: point(px(0.), px(12.)),
            blur_radius: px(28.),
            spread_radius: px(-8.),
            inset: false,
        },
        BoxShadow {
            color: tokens.shadow,
            offset: point(px(0.), px(3.)),
            blur_radius: px(8.),
            spread_radius: px(-2.),
            inset: false,
        },
    ]
}

/// Convert a core sRGB value into a GPUI color.
pub fn color(value: Rgb) -> Hsla {
    Hsla::from(rgb((u32::from(value.r) << 16)
        | (u32::from(value.g) << 8)
        | u32::from(value.b)))
}

/// Quantize an opaque GPUI color back to the persistent `#RRGGBB` form.
pub fn color_hex(value: Hsla) -> ColorHex {
    let value = Rgba::from(value);
    let channel = |channel: f32| (channel.clamp(0., 1.) * 255.).round() as u8;
    ColorHex::from_rgb(channel(value.r), channel(value.g), channel(value.b))
}

fn with_alpha(value: Rgb, alpha: f32) -> Hsla {
    let mut color = color(value);
    color.a = alpha;
    color
}

fn with_hsla_alpha(mut color: Hsla, alpha: f32) -> Hsla {
    color.a = alpha;
    color
}

/// Fill for the main page surface. Solid windows use an opaque tinted fill;
/// translucent materials keep a tinted glass layer so the base palette still
/// affects the window without covering the real backdrop. Gradient mode
/// blends the background and surface tones across the page.
pub fn page_background(resolved: &ResolvedAppearance, tokens: &Tokens) -> Background {
    let gradient = resolved.surface_pattern == SurfacePattern::Gradient && !resolved.high_contrast;
    if resolved.material.is_translucent() {
        if gradient {
            linear_gradient(
                135.,
                linear_color_stop(with_hsla_alpha(tokens.surface, GLASS_SURFACE_ALPHA), 0.),
                linear_color_stop(
                    with_hsla_alpha(tokens.background, GLASS_BACKGROUND_ALPHA),
                    1.,
                ),
            )
        } else {
            solid_background(with_hsla_alpha(tokens.surface, GLASS_SURFACE_ALPHA))
        }
    } else if gradient {
        linear_gradient(
            135.,
            linear_color_stop(tokens.background, 0.),
            linear_color_stop(tokens.surface, 1.),
        )
    } else {
        solid_background(tokens.surface)
    }
}

/// Fill for the window root. Translucent materials must stay transparent so
/// the OS backdrop is visible; solid windows can show the page gradient or
/// the base background color directly.
pub fn root_fill(resolved: &ResolvedAppearance, tokens: &Tokens) -> Background {
    if resolved.material.is_translucent() {
        return solid_background(hsla(0., 0., 0., 0.));
    }
    if resolved.surface_pattern == SurfacePattern::Gradient && !resolved.high_contrast {
        linear_gradient(
            135.,
            linear_color_stop(tokens.background, 0.),
            linear_color_stop(tokens.surface, 1.),
        )
    } else {
        solid_background(tokens.background)
    }
}

/// Apply the complete resolved palette and motion policy to GPUI and the
/// window surface. This is the only place that translates unis tokens into
/// framework theme fields.
pub fn apply_appearance(
    resolved: &ResolvedAppearance,
    mut window: Option<&mut Window>,
    cx: &mut App,
) {
    cx.set_global(ActiveUnisAppearance(*resolved));
    // Framework widgets consult this flag for their own transitions and
    // continuous indicators. Resolve it from the effective level so an
    // explicit Full choice overrides a Windows animation preference, and
    // reduced/off stop spinners and tooltip slides rather than relying on
    // every third-party widget reading unis motion tokens.
    cx.set_reduce_motion(!matches!(resolved.motion, EffectiveMotion::Full));
    let mode = if resolved.theme.is_dark() {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, window.as_deref_mut(), cx);
    let palette = resolved.palette;
    Theme::update(cx, |theme| {
        theme.font_family = UI_FONT_FAMILY.into();
        let background = color(palette.background);
        let surface = color(palette.surface);
        let raised = color(palette.raised);
        let border = if resolved.high_contrast {
            color(palette.border)
        } else {
            with_alpha(palette.border, 0.28)
        };
        let text = color(palette.text);
        let muted_text = color(palette.text_muted);
        let accent = color(palette.accent);
        let accent_hover = color(palette.accent_hover);
        let accent_pressed = color(palette.accent_pressed);
        let accent_foreground = color(palette.accent_foreground);
        let accent_subtle = color(palette.accent_subtle);
        let accent_text = color(palette.accent_text);
        let danger = color(palette.danger);
        let danger_foreground = color(palette.danger_foreground);
        let warning = color(palette.warning);
        let warning_foreground = color(palette.warning_foreground);
        let success = color(palette.success);
        let success_foreground = color(palette.success_foreground);
        let muted = color(palette.muted);
        let hover = color(palette.hover);
        let dark = resolved.theme.is_dark();
        // Lists read as rows of data, not a grid: only the header keeps a
        // rule, while high contrast restores row rules so every boundary
        // stays visible without relying on fill contrast.
        let table_row_border = if resolved.high_contrast {
            color(palette.border)
        } else {
            hsla(0., 0., 0., 0.)
        };
        let table_head = if resolved.high_contrast {
            surface
        } else {
            with_alpha(palette.text, if dark { 0.035 } else { 0.022 })
        };
        let table_hover = if resolved.high_contrast {
            hover
        } else {
            with_alpha(palette.text, if dark { 0.06 } else { 0.045 })
        };
        let table_active = if resolved.high_contrast {
            with_alpha(palette.accent, 0.30)
        } else {
            accent_subtle
        };
        let translucent = resolved.material.is_translucent();
        let chrome = if translucent {
            hsla(0., 0., 0., 0.)
        } else {
            surface
        };
        let gradient =
            resolved.surface_pattern == SurfacePattern::Gradient && !resolved.high_contrast;
        let table = if translucent || gradient {
            hsla(0., 0., 0., 0.)
        } else {
            surface
        };

        theme.background = background;
        theme.foreground = text;
        theme.border = border;
        theme.input = border;
        theme.ring = color(palette.focus);
        theme.caret = accent_text;
        theme.accent = accent_subtle;
        theme.accent_foreground = accent_text;
        theme.primary = accent;
        theme.primary_hover = accent_hover;
        theme.primary_active = accent_pressed;
        theme.primary_foreground = accent_foreground;
        theme.button = muted;
        theme.button_hover = hover;
        theme.button_active = muted;
        theme.button_foreground = text;
        theme.button_primary = accent;
        theme.button_primary_hover = accent_hover;
        theme.button_primary_active = accent_pressed;
        theme.button_primary_foreground = accent_foreground;
        theme.button_secondary = muted;
        theme.button_secondary_hover = hover;
        theme.button_secondary_active = muted;
        theme.button_secondary_foreground = text;
        theme.button_danger = danger;
        theme.button_danger_hover = danger;
        theme.button_danger_active = danger;
        theme.button_danger_foreground = danger_foreground;
        theme.danger = danger;
        theme.danger_hover = danger;
        theme.danger_active = danger;
        theme.danger_foreground = danger_foreground;
        theme.warning = warning;
        theme.warning_hover = warning;
        theme.warning_active = warning;
        theme.warning_foreground = warning_foreground;
        theme.success = success;
        theme.success_hover = success;
        theme.success_active = success;
        theme.success_foreground = success_foreground;
        theme.info = accent_subtle;
        theme.info_hover = accent_subtle;
        theme.info_active = accent_subtle;
        theme.info_foreground = accent_text;
        theme.button_info = accent;
        theme.button_info_hover = accent_hover;
        theme.button_info_active = accent_pressed;
        theme.button_info_foreground = accent_foreground;
        theme.button_warning = warning;
        theme.button_warning_hover = warning;
        theme.button_warning_active = warning;
        theme.button_warning_foreground = warning_foreground;
        theme.button_success = success;
        theme.button_success_hover = success;
        theme.button_success_active = success;
        theme.button_success_foreground = success_foreground;
        theme.muted = muted;
        theme.muted_foreground = muted_text;
        theme.link = accent_text;
        theme.link_hover = accent;
        theme.link_active = accent_pressed;
        theme.selection = accent_subtle;
        theme.colors.list = surface;
        theme.list_hover = hover;
        theme.list_active = accent_subtle;
        theme.list_active_border = color(palette.accent);
        theme.list_head = surface;
        theme.list_even = background;
        theme.list_highlight_foreground = accent_text;
        theme.popover = raised;
        theme.popover_foreground = text;
        theme.group_box = surface;
        theme.group_box_foreground = text;
        theme.table = table;
        theme.table_hover = table_hover;
        theme.table_active = table_active;
        theme.table_active_border = color(palette.accent);
        theme.table_even = background;
        theme.table_head = table_head;
        theme.table_head_foreground = muted_text;
        theme.table_foot = surface;
        theme.table_foot_foreground = muted_text;
        theme.table_row_border = table_row_border;
        theme.tab = muted;
        theme.tab_active = accent_subtle;
        theme.tab_active_foreground = text;
        theme.tab_foreground = muted_text;
        theme.tab_bar = surface;
        theme.tab_bar_segmented = muted;
        theme.title_bar = chrome;
        theme.title_bar_border = border;
        theme.status_bar = surface;
        theme.status_bar_border = border;
        theme.sidebar = surface;
        theme.sidebar_border = border;
        theme.sidebar_foreground = text;
        theme.sidebar_accent = accent_subtle;
        theme.sidebar_accent_foreground = text;
        theme.sidebar_primary = accent;
        theme.sidebar_primary_foreground = accent_foreground;
        theme.scrollbar = with_alpha(palette.border, 0.25);
        theme.scrollbar_thumb = with_alpha(palette.border, 0.85);
        theme.scrollbar_thumb_hover = color(palette.text_muted);
        theme.progress_bar = accent;
        theme.overlay = with_alpha(palette.overlay, 0.38);
        theme.transparent = hsla(0., 0., 0., 0.);
        theme.focus_ring = true;
        theme.motion = motion_tokens(resolved.motion);
    });
    if let Some(window) = window {
        window.set_background_appearance(match resolved.material {
            EffectiveWindowMaterial::Solid => WindowBackgroundAppearance::Opaque,
            EffectiveWindowMaterial::Acrylic => WindowBackgroundAppearance::Blurred,
            EffectiveWindowMaterial::Mica => WindowBackgroundAppearance::MicaBackdrop,
            EffectiveWindowMaterial::MicaAlt => WindowBackgroundAppearance::MicaAltBackdrop,
        });
    }
}

/// Shared motion tokens. Views consume these presets instead of choosing
/// durations and distances independently.
pub fn motion_tokens(level: EffectiveMotion) -> MotionTokens {
    let mut tokens = MotionTokens::default();
    match level {
        EffectiveMotion::Full => {}
        EffectiveMotion::Reduced => {
            tokens.duration_fast = Duration::from_millis(90);
            tokens.duration_normal = Duration::from_millis(120);
            tokens.duration_slow = Duration::from_millis(140);
            tokens.distance_short = rems(0.);
            tokens.distance_medium = rems(0.);
            tokens.spring_control = gpui_kit::base::Spring::new(Duration::ZERO);
            tokens.spring_move = gpui_kit::base::Spring::new(Duration::ZERO);
        }
        EffectiveMotion::Off => {
            tokens.duration_fast = Duration::ZERO;
            tokens.duration_normal = Duration::ZERO;
            tokens.duration_slow = Duration::ZERO;
            tokens.distance_short = rems(0.);
            tokens.distance_medium = rems(0.);
            tokens.spring_control = gpui_kit::base::Spring::new(Duration::ZERO);
            tokens.spring_move = gpui_kit::base::Spring::new(Duration::ZERO);
        }
    }
    tokens
}

/// Shared timing for transitions owned directly by unis views.
pub const MOTION_FAST: Duration = Duration::from_millis(120);
pub const MOTION_NORMAL: Duration = Duration::from_millis(220);

/// One level's concrete behaviour for surfaces owned by unis views.
///
/// Full motion uses one short fade with a small rise and a centered reveal;
/// reduced keeps only a quicker fade; off switches immediately. The same
/// values drive the modal entrance, row updates, and scroll settling so all
/// three levels stay consistent across surfaces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionSpec {
    pub modal_fade: Duration,
    pub modal_offset: Pixels,
    pub modal_scale: f32,
    pub page_fade: Duration,
    pub page_offset: Pixels,
    pub row_fade: Duration,
    pub row_offset: Pixels,
    pub row_settle: Duration,
    pub group_settle: Duration,
    pub details_reflow: Duration,
    pub details_fade: Duration,
    pub content_fade: Duration,
    pub content_offset: Pixels,
}

pub fn motion_spec(level: EffectiveMotion) -> MotionSpec {
    match level {
        EffectiveMotion::Full => MotionSpec {
            modal_fade: Duration::from_millis(220),
            modal_offset: px(8.),
            modal_scale: 0.96,
            page_fade: Duration::from_millis(160),
            page_offset: px(10.),
            row_fade: Duration::from_millis(160),
            row_offset: px(6.),
            row_settle: Duration::from_millis(160),
            group_settle: Duration::from_millis(220),
            details_reflow: Duration::from_millis(220),
            details_fade: Duration::from_millis(220),
            content_fade: Duration::from_millis(120),
            content_offset: px(6.),
        },
        EffectiveMotion::Reduced => MotionSpec {
            modal_fade: Duration::from_millis(120),
            modal_offset: px(0.),
            modal_scale: 1.0,
            page_fade: Duration::from_millis(100),
            page_offset: px(0.),
            row_fade: Duration::from_millis(110),
            row_offset: px(0.),
            row_settle: Duration::from_millis(110),
            group_settle: Duration::from_millis(120),
            details_reflow: Duration::ZERO,
            details_fade: Duration::from_millis(120),
            content_fade: Duration::from_millis(90),
            content_offset: px(0.),
        },
        EffectiveMotion::Off => MotionSpec {
            modal_fade: Duration::ZERO,
            modal_offset: px(0.),
            modal_scale: 1.0,
            page_fade: Duration::ZERO,
            page_offset: px(0.),
            row_fade: Duration::ZERO,
            row_offset: px(0.),
            row_settle: Duration::ZERO,
            group_settle: Duration::ZERO,
            details_reflow: Duration::ZERO,
            details_fade: Duration::ZERO,
            content_fade: Duration::ZERO,
            content_offset: px(0.),
        },
    }
}

/// Eased progress in `[0, 1]` for a one-shot transition of `duration`.
pub fn motion_progress(started: Instant, now: Instant, duration: Duration) -> f32 {
    if duration.is_zero() {
        return 1.0;
    }
    let elapsed = now.saturating_duration_since(started);
    (elapsed.as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0)
}

/// Decelerating ease used for all short one-shot transitions.
pub fn ease_out_cubic(progress: f32) -> f32 {
    1.0 - (1.0 - progress.clamp(0.0, 1.0)).powi(3)
}

/// Schedule another render while a view-driven transition is still active.
///
/// GPUI only permits `request_animation_frame` from element lifecycle methods,
/// while list rows are assembled by a view's `render`. The next-frame callback
/// keeps the same frame-demand guarantee without a per-row timer.
pub fn request_render_frame(window: &Window, view: EntityId) {
    window.on_next_frame(move |_, cx| cx.notify(view));
}

/// A one-shot entrance for a surface that has just appeared.
///
/// Framework animations already honor `reduce_motion`; returning none for the
/// reduced and off levels also keeps new view code from accidentally bypassing
/// the same policy before a component mounts.
pub fn entrance_animation(cx: &App, duration: Duration) -> Option<Animation> {
    let motion = active_motion(cx);
    if !matches!(motion, EffectiveMotion::Full) {
        return None;
    }
    Some(Animation::new(duration).with_easing(|progress| 1.0 - (1.0 - progress).powi(3)))
}

fn active_motion(cx: &App) -> EffectiveMotion {
    cx.try_global::<ActiveUnisAppearance>()
        .map(|appearance| appearance.0.motion)
        .unwrap_or(EffectiveMotion::Full)
}

/// Effective motion level for view-owned transitions.
pub fn effective_motion(cx: &App) -> EffectiveMotion {
    active_motion(cx)
}

/// Opacity and vertical offset for one frame of an entrance.
///
/// The first frame is faint rather than fully transparent so the element is
/// still painted and discoverable by accessibility and test observation on
/// the frame it mounts.
const ENTRANCE_START_OPACITY: f32 = 0.05;

/// Fade opacity for an eased entrance. The first frame starts just above
/// transparent so mounted controls remain discoverable without a hard cut.
pub fn entrance_opacity(eased: f32) -> f32 {
    let eased = eased.clamp(0., 1.);
    ENTRANCE_START_OPACITY + (1.0 - ENTRANCE_START_OPACITY) * eased
}

fn entrance_frame(
    motion: EffectiveMotion,
    elapsed: Duration,
    duration: Duration,
    offset: Pixels,
) -> (f32, Pixels) {
    if matches!(motion, EffectiveMotion::Off) || duration.is_zero() {
        return (1.0, px(0.));
    }
    let progress = (elapsed.as_secs_f32() / duration.as_secs_f32()).clamp(0., 1.);
    let eased = 1.0 - (1.0 - progress).powi(3);
    let opacity = entrance_opacity(eased);
    match motion {
        EffectiveMotion::Full => (opacity, offset * (1.0 - eased)),
        EffectiveMotion::Reduced => (opacity, px(0.)),
        EffectiveMotion::Off => (1.0, px(0.)),
    }
}

/// The same one-shot fade used by `with_entrance`, without consulting GPUI's
/// global reduced-motion switch. That switch finishes every animation at
/// once, but reduced motion here keeps a short fade and removes only movement.
struct EntranceElement<E> {
    id: ElementId,
    element: Option<E>,
    motion: EffectiveMotion,
    duration: Duration,
    offset: Pixels,
}

struct EntranceState {
    started_at: Instant,
}

impl<E> Element for EntranceElement<E>
where
    E: Styled + IntoElement + 'static,
{
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        window.with_element_state(
            global_id.expect("entrance element needs a global id"),
            |state: Option<EntranceState>, window| {
                let now = cx.background_executor().now();
                let state = state.unwrap_or(EntranceState { started_at: now });
                let elapsed = now.saturating_duration_since(state.started_at);
                let (opacity, offset) =
                    entrance_frame(self.motion, elapsed, self.duration, self.offset);
                if elapsed < self.duration {
                    window.request_animation_frame();
                }
                let element = self
                    .element
                    .take()
                    .expect("entrance element should be laid out once");
                let element = element.opacity(opacity);
                let mut element = if offset == px(0.) {
                    element.into_any_element()
                } else {
                    element.relative().top(offset).into_any_element()
                };
                ((element.request_layout(window, cx), element), state)
            },
        )
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        element: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        element.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        element: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        element.paint(window, cx);
    }
}

/// Wrap a short, one-shot entrance.
///
/// Full motion fades in while moving from `offset` to the final position;
/// reduced motion keeps a shorter fade without moving; off is immediate.
/// Keeping the motion on the wrapper means the child's layout, focus handles,
/// and scroll state are not rebuilt by the animation itself.
pub fn with_entrance<E>(
    element: E,
    id: impl Into<ElementId>,
    cx: &App,
    duration: Duration,
    offset: Pixels,
) -> AnyElement
where
    E: Styled + IntoElement + 'static,
{
    let motion = active_motion(cx);
    if matches!(motion, EffectiveMotion::Off) || duration.is_zero() {
        return element.into_any_element();
    }
    let duration = match motion {
        EffectiveMotion::Reduced => duration.min(Duration::from_millis(120)),
        EffectiveMotion::Full => duration,
        EffectiveMotion::Off => Duration::ZERO,
    };
    let offset = match motion {
        EffectiveMotion::Reduced => px(0.),
        EffectiveMotion::Full => offset,
        EffectiveMotion::Off => px(0.),
    };
    EntranceElement {
        id: id.into(),
        element: Some(element),
        motion,
        duration,
        offset,
    }
    .into_any_element()
}

/// The root is transparent only when a real platform backdrop is active.
pub fn root_background(resolved: &ResolvedAppearance, tokens: &Tokens) -> Hsla {
    if resolved.material.is_translucent() {
        hsla(0., 0., 0., 0.)
    } else {
        tokens.background
    }
}

/// Select the concrete mode used by status/preview samples.
pub fn resolved_mode(preference: ThemePreference, dark_system: bool) -> bool {
    match preference {
        ThemePreference::System => dark_system,
        ThemePreference::Light => false,
        ThemePreference::Dark => true,
    }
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

    pub const DIVIDER: Pixels = px(1.);

    pub const RADIUS_SM: Pixels = px(4.);
    pub const RADIUS_MD: Pixels = px(6.);
    pub const RADIUS_LG: Pixels = px(10.);
    pub const RADIUS_PILL: Pixels = px(999.);

    pub const FONT_XS: Pixels = px(12.);
    pub const FONT_SM: Pixels = px(13.);
    pub const FONT_MD: Pixels = px(14.);
    pub const FONT_LG: Pixels = px(16.);
    pub const FONT_XL: Pixels = px(20.);
    pub const FONT_2XL: Pixels = px(24.);

    pub const ICON_SM: Pixels = px(14.);
    pub const ICON_MD: Pixels = px(16.);
    pub const ICON_LG: Pixels = px(28.);
    pub const ICON_XL: Pixels = px(36.);

    pub const AVATAR_SM: Pixels = px(24.);
    pub const AVATAR_LG: Pixels = px(44.);

    pub const TOOLBAR_HEIGHT: Pixels = px(52.);
    pub const NAVIGATION_HEIGHT: Pixels = px(44.);
    pub const NAVIGATION_TAB_HEIGHT: Pixels = px(32.);
    pub const TABLE_HEADER_HEIGHT: Pixels = px(34.);
    pub const TABLE_ROW_HEIGHT: Pixels = px(36.);
    pub const TABLE_CELL_PAD_X: Pixels = px(12.);
    pub const TABLE_SELECTION_MARKER: Pixels = px(3.);
    pub const DETAILS_WIDTH: Pixels = px(312.);
    pub const STATUS_BAR_HEIGHT: Pixels = px(28.);
    pub const TASK_DOCK_HEIGHT: Pixels = px(176.);
    pub const TASK_STRIP_HEIGHT: Pixels = px(44.);
    pub const REVIEW_STRIP_HEIGHT: Pixels = px(44.);
    pub const SEARCH_WIDTH: Pixels = px(340.);
    pub const SEARCH_MIN_WIDTH: Pixels = px(180.);
    pub const SETTINGS_CONTENT_WIDTH: Pixels = px(760.);
    pub const SETTINGS_THEME_TILE_WIDTH: Pixels = px(156.);
    pub const SETTINGS_THEME_PREVIEW_HEIGHT: Pixels = px(68.);
    pub const SETTINGS_THEME_LABEL_HEIGHT: Pixels = px(24.);
    pub const SETTINGS_BASE_TILE_WIDTH: Pixels = px(136.);
    pub const SETTINGS_BASE_PREVIEW_HEIGHT: Pixels = px(68.);
    pub const SETTINGS_PREVIEW_SIDEBAR: Pixels = px(26.);
    pub const SETTINGS_SWATCH: Pixels = px(36.);
    pub const SETTINGS_SWATCH_DOT: Pixels = px(24.);
    pub const SETTINGS_CHOICE_HEIGHT: Pixels = px(30.);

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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::px;

    use super::entrance_frame;
    use unis_core::EffectiveMotion;

    #[test]
    fn full_entrance_fades_and_settles_from_its_offset() {
        let duration = Duration::from_millis(100);
        let (start_opacity, start_offset) =
            entrance_frame(EffectiveMotion::Full, Duration::ZERO, duration, px(10.));
        assert!((start_opacity - 0.05).abs() < 1e-4);
        assert_eq!(start_offset, px(10.));

        let (mid_opacity, mid_offset) = entrance_frame(
            EffectiveMotion::Full,
            Duration::from_millis(50),
            duration,
            px(10.),
        );
        assert!((mid_opacity - 0.88125).abs() < 1e-4);
        assert_eq!(mid_offset, px(1.25));

        let (end_opacity, end_offset) = entrance_frame(
            EffectiveMotion::Full,
            Duration::from_millis(150),
            duration,
            px(10.),
        );
        assert_eq!(end_opacity, 1.);
        assert_eq!(end_offset, px(0.));
    }

    #[test]
    fn reduced_entrance_keeps_the_fade_without_moving() {
        let duration = Duration::from_millis(120);
        let (start_opacity, start_offset) =
            entrance_frame(EffectiveMotion::Reduced, Duration::ZERO, duration, px(10.));
        assert!((start_opacity - 0.05).abs() < 1e-4);
        assert_eq!(start_offset, px(0.));

        let (mid_opacity, mid_offset) = entrance_frame(
            EffectiveMotion::Reduced,
            Duration::from_millis(60),
            duration,
            px(10.),
        );
        assert!((mid_opacity - 0.88125).abs() < 1e-4);
        assert_eq!(mid_offset, px(0.));

        let (end_opacity, end_offset) =
            entrance_frame(EffectiveMotion::Reduced, duration, duration, px(10.));
        assert_eq!(end_opacity, 1.);
        assert_eq!(end_offset, px(0.));
    }

    #[test]
    fn off_entrance_is_immediately_settled() {
        assert_eq!(
            entrance_frame(
                EffectiveMotion::Off,
                Duration::ZERO,
                Duration::from_millis(180),
                px(10.),
            ),
            (1., px(0.))
        );
    }
}
