//! User-selectable appearance and motion, resolved without any UI dependencies.
//!
//! Views consume a resolved semantic palette instead of branching on theme
//! preferences. Accent and status scales are derived here so every supported
//! combination retains readable text, controls, focus, and destructive actions.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

const MIN_TEXT_CONTRAST: f32 = 4.5;
const MIN_CONTROL_CONTRAST: f32 = 3.0;

/// An opaque sRGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// WCAG 2.x relative luminance for sRGB.
    pub fn luminance(self) -> f32 {
        fn channel(value: u8) -> f32 {
            let value = f32::from(value) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    /// WCAG contrast ratio in the range 1..=21.
    pub fn contrast(self, other: Self) -> f32 {
        let light = self.luminance().max(other.luminance());
        let dark = self.luminance().min(other.luminance());
        (light + 0.05) / (dark + 0.05)
    }
}

/// A validated `#RRGGBB` color used in persistent settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ColorHex(Rgb);

impl ColorHex {
    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self(Rgb::new(r, g, b))
    }

    pub const fn rgb(self) -> Rgb {
        self.0
    }

    /// Parse strict six-digit RGB hex, accepting either case and an optional `#`.
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        let value = value.strip_prefix('#').unwrap_or(value);
        if value.len() != 6 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let r = u8::from_str_radix(&value[0..2], 16).ok()?;
        let g = u8::from_str_radix(&value[2..4], 16).ok()?;
        let b = u8::from_str_radix(&value[4..6], 16).ok()?;
        Some(Self::from_rgb(r, g, b))
    }
}

impl Default for ColorHex {
    fn default() -> Self {
        Self::from_rgb(0x00, 0x67, 0xC0)
    }
}

impl fmt::Display for ColorHex {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "#{:02X}{:02X}{:02X}",
            self.0.r, self.0.g, self.0.b
        )
    }
}

impl Serialize for ColorHex {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for ColorHex {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).ok_or_else(|| serde::de::Error::custom("expected a #RRGGBB color"))
    }
}

/// Whether the interface follows Windows or forces a light/dark theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

/// A validated surface tint preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BasePalettePreset {
    Neutral,
    Cool,
    Warm,
    Sage,
}

impl BasePalettePreset {
    pub const ALL: [Self; 4] = [Self::Neutral, Self::Cool, Self::Warm, Self::Sage];

    pub const fn seed(self) -> ColorHex {
        match self {
            Self::Neutral => ColorHex::from_rgb(0x5B, 0x63, 0x73),
            Self::Cool => ColorHex::from_rgb(0x3B, 0x6E, 0xA5),
            Self::Warm => ColorHex::from_rgb(0x9A, 0x6A, 0x43),
            Self::Sage => ColorHex::from_rgb(0x58, 0x7A, 0x62),
        }
    }
}

/// The base tint used to derive both light and dark surface hierarchies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BasePalettePreference {
    #[default]
    Neutral,
    Cool,
    Warm,
    Sage,
    Custom(ColorHex),
}

impl From<BasePalettePreset> for BasePalettePreference {
    fn from(value: BasePalettePreset) -> Self {
        match value {
            BasePalettePreset::Neutral => Self::Neutral,
            BasePalettePreset::Cool => Self::Cool,
            BasePalettePreset::Warm => Self::Warm,
            BasePalettePreset::Sage => Self::Sage,
        }
    }
}

impl BasePalettePreference {
    pub const fn seed(self) -> ColorHex {
        match self {
            Self::Neutral => BasePalettePreset::Neutral.seed(),
            Self::Cool => BasePalettePreset::Cool.seed(),
            Self::Warm => BasePalettePreset::Warm.seed(),
            Self::Sage => BasePalettePreset::Sage.seed(),
            Self::Custom(color) => color,
        }
    }
}

/// A validated, accessible-by-construction accent preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccentPreset {
    Blue,
    Teal,
    Violet,
    Amber,
    Rose,
}

impl AccentPreset {
    pub const ALL: [Self; 5] = [
        Self::Blue,
        Self::Teal,
        Self::Violet,
        Self::Amber,
        Self::Rose,
    ];

    pub const fn seed(self) -> ColorHex {
        match self {
            Self::Blue => ColorHex::from_rgb(0x00, 0x67, 0xC0),
            Self::Teal => ColorHex::from_rgb(0x00, 0x78, 0x7A),
            Self::Violet => ColorHex::from_rgb(0x69, 0x4C, 0xC7),
            Self::Amber => ColorHex::from_rgb(0xA4, 0x5F, 0x00),
            Self::Rose => ColorHex::from_rgb(0xB4, 0x2B, 0x61),
        }
    }
}

/// Where the accent color comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccentPreference {
    #[default]
    System,
    Preset(AccentPreset),
    Custom(ColorHex),
}

impl AccentPreference {
    pub fn seed(self, system_accent: ColorHex) -> ColorHex {
        match self {
            Self::System => system_accent,
            Self::Preset(preset) => preset.seed(),
            Self::Custom(color) => color,
        }
    }
}

/// Window surface material preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowMaterialPreference {
    #[default]
    System,
    Solid,
    Acrylic,
    Mica,
    MicaAlt,
}

/// How large page surfaces are filled from the resolved base tone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfacePattern {
    #[default]
    Solid,
    Gradient,
}

/// Motion preference, independent of long-running task progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionPreference {
    #[default]
    System,
    Full,
    Reduced,
    Off,
}

/// The five appearance groups persisted in the interface settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    pub theme: ThemePreference,
    pub base_palette: BasePalettePreference,
    pub surface_pattern: SurfacePattern,
    pub accent: AccentPreference,
    pub material: WindowMaterialPreference,
    pub motion: MotionPreference,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            base_palette: BasePalettePreference::Neutral,
            surface_pattern: SurfacePattern::Solid,
            accent: AccentPreference::System,
            material: WindowMaterialPreference::System,
            motion: MotionPreference::System,
        }
    }
}

/// System appearance reported by the platform layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemTheme {
    Light,
    Dark,
}

/// Colors supplied by Windows when a high-contrast scheme is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemHighContrastColors {
    pub background: Rgb,
    pub text: Rgb,
    pub highlight: Rgb,
    pub highlight_text: Rgb,
    pub control: Rgb,
    pub control_text: Rgb,
}

impl Default for SystemHighContrastColors {
    fn default() -> Self {
        Self {
            background: Rgb::new(0, 0, 0),
            text: Rgb::new(255, 255, 255),
            highlight: Rgb::new(255, 255, 0),
            highlight_text: Rgb::new(0, 0, 0),
            control: Rgb::new(0, 0, 0),
            control_text: Rgb::new(255, 255, 255),
        }
    }
}

/// Why a real material cannot be used in the current environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialUnavailableReason {
    UnsupportedWindowsVersion,
    CompositionDisabled,
    RendererUnsupported,
    TransparencyDisabled,
    HighContrast,
}

/// Renderer and OS capabilities reported by the platform layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MaterialCapabilities {
    /// `None` means Acrylic can be requested on this Windows build.
    pub acrylic_unavailable: Option<MaterialUnavailableReason>,
    /// `None` means Mica can be requested. Transparency and high contrast are
    /// dynamic user/system states and are evaluated separately during resolve.
    pub mica_unavailable: Option<MaterialUnavailableReason>,
    /// `None` means the alternate (tabbed) Mica material can be requested.
    pub mica_alt_unavailable: Option<MaterialUnavailableReason>,
}

impl MaterialCapabilities {
    pub const fn unsupported() -> Self {
        Self {
            acrylic_unavailable: Some(MaterialUnavailableReason::UnsupportedWindowsVersion),
            mica_unavailable: Some(MaterialUnavailableReason::UnsupportedWindowsVersion),
            mica_alt_unavailable: Some(MaterialUnavailableReason::UnsupportedWindowsVersion),
        }
    }
}

/// A snapshot of every OS state that can affect appearance and motion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemAppearance {
    pub theme: SystemTheme,
    pub accent: ColorHex,
    pub transparency_enabled: bool,
    pub animations_enabled: bool,
    pub high_contrast: Option<SystemHighContrastColors>,
    pub materials: MaterialCapabilities,
}

impl Default for SystemAppearance {
    fn default() -> Self {
        Self {
            theme: SystemTheme::Light,
            accent: ColorHex::default(),
            transparency_enabled: false,
            animations_enabled: true,
            high_contrast: None,
            materials: MaterialCapabilities::unsupported(),
        }
    }
}

/// Concrete light/dark theme after following Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedTheme {
    Light,
    Dark,
}

impl ResolvedTheme {
    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }
}

/// Effective material for a new frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectiveWindowMaterial {
    Solid,
    Acrylic,
    Mica,
    MicaAlt,
}

impl EffectiveWindowMaterial {
    pub const fn is_translucent(self) -> bool {
        matches!(self, Self::Acrylic | Self::Mica | Self::MicaAlt)
    }
}

/// Effective motion level for transitions started after the change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectiveMotion {
    Full,
    Reduced,
    Off,
}

/// Semantic colors consumed by every unis view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub background: Rgb,
    pub surface: Rgb,
    pub raised: Rgb,
    pub border: Rgb,
    pub text: Rgb,
    pub text_muted: Rgb,
    pub accent: Rgb,
    pub accent_hover: Rgb,
    pub accent_pressed: Rgb,
    pub accent_foreground: Rgb,
    pub accent_subtle: Rgb,
    pub accent_text: Rgb,
    pub focus: Rgb,
    pub danger: Rgb,
    pub danger_foreground: Rgb,
    pub danger_subtle: Rgb,
    pub warning: Rgb,
    pub warning_foreground: Rgb,
    pub warning_subtle: Rgb,
    pub success: Rgb,
    pub success_foreground: Rgb,
    pub success_subtle: Rgb,
    pub muted: Rgb,
    pub hover: Rgb,
    pub selection: Rgb,
    pub selection_foreground: Rgb,
    pub overlay: Rgb,
}

/// The fully resolved appearance consumed by the UI.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedAppearance {
    pub theme: ResolvedTheme,
    pub palette: Palette,
    pub surface_pattern: SurfacePattern,
    pub high_contrast: bool,
    pub requested_accent: ColorHex,
    pub resolved_accent: ColorHex,
    pub accent_adjusted: bool,
    pub motion: EffectiveMotion,
    pub material: EffectiveWindowMaterial,
    pub material_fallback: Option<MaterialUnavailableReason>,
    pub acrylic_available: bool,
    pub mica_available: bool,
    pub mica_alt_available: bool,
}

impl Default for ResolvedAppearance {
    fn default() -> Self {
        AppearanceSettings::default().resolve(&SystemAppearance::default())
    }
}

impl AppearanceSettings {
    /// Resolve preferences against the latest system snapshot.
    pub fn resolve(self, system: &SystemAppearance) -> ResolvedAppearance {
        let theme = match self.theme {
            ThemePreference::System => match system.theme {
                SystemTheme::Light => ResolvedTheme::Light,
                SystemTheme::Dark => ResolvedTheme::Dark,
            },
            ThemePreference::Light => ResolvedTheme::Light,
            ThemePreference::Dark => ResolvedTheme::Dark,
        };
        let motion = match self.motion {
            MotionPreference::System if system.animations_enabled => EffectiveMotion::Full,
            MotionPreference::System => EffectiveMotion::Off,
            MotionPreference::Full => EffectiveMotion::Full,
            MotionPreference::Reduced => EffectiveMotion::Reduced,
            MotionPreference::Off => EffectiveMotion::Off,
        };
        let acrylic_available =
            material_unavailable_reason(system, WindowMaterialPreference::Acrylic).is_none();
        let mica_available = mica_unavailable_reason(system).is_none();
        let mica_alt_available =
            material_unavailable_reason(system, WindowMaterialPreference::MicaAlt).is_none();
        let (material, material_fallback) = resolve_material(self.material, system);
        let surface_pattern = if system.high_contrast.is_some() {
            SurfacePattern::Solid
        } else {
            self.surface_pattern
        };
        let requested_accent = self.accent.seed(system.accent);

        if let Some(colors) = system.high_contrast {
            let palette = high_contrast_palette(colors);
            let resolved_accent =
                ColorHex::from_rgb(colors.highlight.r, colors.highlight.g, colors.highlight.b);
            return ResolvedAppearance {
                theme,
                palette,
                surface_pattern,
                high_contrast: true,
                requested_accent,
                resolved_accent,
                accent_adjusted: requested_accent != resolved_accent,
                motion,
                material,
                material_fallback,
                acrylic_available,
                mica_available,
                mica_alt_available,
            };
        }

        let surfaces = derive_surfaces(theme, self.base_palette.seed().rgb());
        let accent = derive_accent(theme, requested_accent.rgb(), &surfaces);
        let palette = Palette {
            danger: accent::derive_status(theme, surfaces.surface, Rgb::new(0xC4, 0x2B, 0x1C)).0,
            danger_foreground: accent::derive_status(
                theme,
                surfaces.surface,
                Rgb::new(0xC4, 0x2B, 0x1C),
            )
            .1,
            danger_subtle: mix(
                surfaces.surface,
                Rgb::new(0xC4, 0x2B, 0x1C),
                if theme.is_dark() { 0.20 } else { 0.10 },
            ),
            warning: accent::derive_status(theme, surfaces.surface, Rgb::new(0x9D, 0x5D, 0x00)).0,
            warning_foreground: accent::derive_status(
                theme,
                surfaces.surface,
                Rgb::new(0x9D, 0x5D, 0x00),
            )
            .1,
            warning_subtle: mix(
                surfaces.surface,
                Rgb::new(0x9D, 0x5D, 0x00),
                if theme.is_dark() { 0.20 } else { 0.10 },
            ),
            success: accent::derive_status(theme, surfaces.surface, Rgb::new(0x15, 0x80, 0x3D)).0,
            success_foreground: accent::derive_status(
                theme,
                surfaces.surface,
                Rgb::new(0x15, 0x80, 0x3D),
            )
            .1,
            success_subtle: mix(
                surfaces.surface,
                Rgb::new(0x15, 0x80, 0x3D),
                if theme.is_dark() { 0.20 } else { 0.10 },
            ),
            accent: accent.fill,
            accent_hover: accent.hover,
            accent_pressed: accent.pressed,
            accent_foreground: accent.foreground,
            accent_subtle: accent.subtle,
            accent_text: accent.text,
            focus: accent.focus,
            selection: accent.subtle,
            selection_foreground: surfaces.text,
            ..surfaces
        };
        let resolved_accent =
            ColorHex::from_rgb(palette.accent.r, palette.accent.g, palette.accent.b);
        ResolvedAppearance {
            theme,
            palette,
            surface_pattern,
            high_contrast: false,
            requested_accent,
            resolved_accent,
            accent_adjusted: requested_accent != resolved_accent,
            motion,
            material,
            material_fallback,
            acrylic_available,
            mica_available,
            mica_alt_available,
        }
    }
}

/// Explain why the real Mica option is currently unavailable, if it is.
pub fn mica_unavailable_reason(system: &SystemAppearance) -> Option<MaterialUnavailableReason> {
    material_unavailable_reason(system, WindowMaterialPreference::Mica)
}

/// Explain why a specific translucent material is unavailable right now.
pub fn material_unavailable_reason(
    system: &SystemAppearance,
    material: WindowMaterialPreference,
) -> Option<MaterialUnavailableReason> {
    let permanently_unavailable = match material {
        WindowMaterialPreference::Solid => return None,
        WindowMaterialPreference::Acrylic => system.materials.acrylic_unavailable,
        WindowMaterialPreference::Mica | WindowMaterialPreference::System => {
            system.materials.mica_unavailable
        }
        WindowMaterialPreference::MicaAlt => system.materials.mica_alt_unavailable,
    };
    // A permanently unavailable capability is the most useful explanation:
    // turning transparency back on must not look like it would enable a
    // material that this Windows version or renderer can never draw.
    if let Some(reason) = permanently_unavailable {
        return Some(reason);
    }
    if system.high_contrast.is_some() {
        return Some(MaterialUnavailableReason::HighContrast);
    }
    if !system.transparency_enabled {
        return Some(MaterialUnavailableReason::TransparencyDisabled);
    }
    None
}

fn resolve_material(
    preference: WindowMaterialPreference,
    system: &SystemAppearance,
) -> (EffectiveWindowMaterial, Option<MaterialUnavailableReason>) {
    if preference == WindowMaterialPreference::Solid {
        return (EffectiveWindowMaterial::Solid, None);
    }
    let requested = match preference {
        WindowMaterialPreference::System => WindowMaterialPreference::Mica,
        other => other,
    };
    match material_unavailable_reason(system, requested) {
        Some(reason) => (EffectiveWindowMaterial::Solid, Some(reason)),
        None => (
            match requested {
                WindowMaterialPreference::Acrylic => EffectiveWindowMaterial::Acrylic,
                WindowMaterialPreference::Mica | WindowMaterialPreference::System => {
                    EffectiveWindowMaterial::Mica
                }
                WindowMaterialPreference::MicaAlt => EffectiveWindowMaterial::MicaAlt,
                WindowMaterialPreference::Solid => EffectiveWindowMaterial::Solid,
            },
            None,
        ),
    }
}

fn high_contrast_palette(colors: SystemHighContrastColors) -> Palette {
    Palette {
        background: colors.background,
        surface: colors.background,
        raised: colors.background,
        border: colors.control_text,
        text: colors.text,
        text_muted: colors.text,
        accent: colors.highlight,
        accent_hover: colors.highlight,
        accent_pressed: colors.highlight,
        accent_foreground: colors.highlight_text,
        accent_subtle: colors.background,
        accent_text: colors.text,
        focus: colors.highlight,
        danger: colors.text,
        danger_foreground: colors.background,
        danger_subtle: colors.background,
        warning: colors.text,
        warning_foreground: colors.background,
        warning_subtle: colors.background,
        success: colors.text,
        success_foreground: colors.background,
        success_subtle: colors.background,
        muted: colors.control,
        hover: colors.control,
        selection: colors.highlight,
        selection_foreground: colors.highlight_text,
        overlay: colors.background,
    }
}

fn derive_surfaces(theme: ResolvedTheme, seed: Rgb) -> Palette {
    let seed_hsl = Hsl::from_rgb(seed);
    let tint = |lightness: f32, max_saturation: f32, amount: f32| {
        Hsl {
            h: seed_hsl.h,
            s: (seed_hsl.s * amount).min(max_saturation),
            l: lightness,
        }
        .to_rgb()
    };
    let dark = theme.is_dark();
    let background = if dark {
        tint(0.090, 0.26, 0.65)
    } else {
        tint(0.945, 0.34, 0.72)
    };
    let surface = if dark {
        tint(0.125, 0.25, 0.60)
    } else {
        tint(0.972, 0.30, 0.62)
    };
    let raised = if dark {
        tint(0.170, 0.22, 0.52)
    } else {
        tint(0.995, 0.16, 0.35)
    };
    let text = ensure_contrast(
        if dark {
            Rgb::new(0xF3, 0xF5, 0xF8)
        } else {
            Rgb::new(0x1B, 0x20, 0x27)
        },
        &[background, surface, raised],
        7.0,
    );
    let text_muted = ensure_contrast(
        mix(
            if dark {
                Rgb::new(0xB8, 0xBF, 0xCB)
            } else {
                Rgb::new(0x5B, 0x64, 0x72)
            },
            surface,
            if dark { 0.08 } else { 0.05 },
        ),
        &[background, surface, raised],
        MIN_TEXT_CONTRAST,
    );
    let border = ensure_contrast(
        if dark {
            Rgb::new(0x70, 0x78, 0x86)
        } else {
            Rgb::new(0x7A, 0x82, 0x8E)
        },
        &[background, surface, raised],
        MIN_CONTROL_CONTRAST,
    );
    let muted = if dark {
        tint(0.205, 0.22, 0.55)
    } else {
        tint(0.915, 0.32, 0.65)
    };
    let hover = if dark {
        tint(0.240, 0.24, 0.60)
    } else {
        tint(0.885, 0.36, 0.72)
    };
    Palette {
        background,
        surface,
        raised,
        border,
        text,
        text_muted,
        accent: background,
        accent_hover: background,
        accent_pressed: background,
        accent_foreground: background,
        accent_subtle: background,
        accent_text: background,
        focus: background,
        danger: background,
        danger_foreground: background,
        danger_subtle: background,
        warning: background,
        warning_foreground: background,
        warning_subtle: background,
        success: background,
        success_foreground: background,
        success_subtle: background,
        muted,
        hover,
        selection: hover,
        selection_foreground: text,
        overlay: if dark {
            Rgb::new(0x00, 0x00, 0x00)
        } else {
            Rgb::new(0x10, 0x14, 0x1A)
        },
    }
}

struct AccentScale {
    fill: Rgb,
    hover: Rgb,
    pressed: Rgb,
    foreground: Rgb,
    subtle: Rgb,
    text: Rgb,
    focus: Rgb,
}

fn derive_accent(theme: ResolvedTheme, seed: Rgb, surfaces: &Palette) -> AccentScale {
    let preferred_lightness = if theme.is_dark() { 0.68 } else { 0.42 };
    let fill = accessible_fill(
        seed,
        surfaces.surface,
        preferred_lightness,
        MIN_CONTROL_CONTRAST,
    );
    let foreground = preferred_foreground(fill);
    let hover = sibling_fill(
        fill,
        surfaces.surface,
        if theme.is_dark() { 0.06 } else { -0.05 },
    );
    let pressed = sibling_fill(
        fill,
        surfaces.surface,
        if theme.is_dark() { -0.05 } else { 0.06 },
    );
    let subtle = mix(
        surfaces.surface,
        fill,
        if theme.is_dark() { 0.22 } else { 0.11 },
    );
    let text = ensure_contrast(fill, &[subtle, surfaces.surface], MIN_TEXT_CONTRAST);
    let focus = ensure_contrast(
        fill,
        &[surfaces.background, surfaces.surface, surfaces.raised],
        MIN_CONTROL_CONTRAST,
    );
    AccentScale {
        fill,
        hover,
        pressed,
        foreground,
        subtle,
        text,
        focus,
    }
}

mod accent {
    use super::*;

    pub(super) fn derive_status(theme: ResolvedTheme, surface: Rgb, seed: Rgb) -> (Rgb, Rgb) {
        let preferred = if theme.is_dark() { 0.68 } else { 0.42 };
        let fill = accessible_fill(seed, surface, preferred, MIN_TEXT_CONTRAST);
        (fill, preferred_foreground(fill))
    }
}

fn accessible_fill(seed: Rgb, surface: Rgb, preferred_lightness: f32, min_surface: f32) -> Rgb {
    let hsl = Hsl::from_rgb(seed);
    let mut best: Option<(f32, Rgb)> = None;
    for step in 0..=200 {
        let lightness = step as f32 / 200.0;
        let candidate = Hsl {
            h: hsl.h,
            s: hsl.s,
            l: lightness,
        }
        .to_rgb();
        let foreground = preferred_foreground(candidate);
        if candidate.contrast(surface) >= min_surface + 0.01
            && candidate.contrast(foreground) >= MIN_TEXT_CONTRAST + 0.01
        {
            let distance = (lightness - preferred_lightness).abs();
            if best.is_none_or(|(best_distance, _)| distance < best_distance) {
                best = Some((distance, candidate));
            }
        }
    }
    best.map(|(_, color)| color).unwrap_or_else(|| {
        if Rgb::new(0, 0, 0).contrast(surface) >= Rgb::new(255, 255, 255).contrast(surface) {
            Rgb::new(0, 0, 0)
        } else {
            Rgb::new(255, 255, 255)
        }
    })
}

fn sibling_fill(fill: Rgb, surface: Rgb, lightness_delta: f32) -> Rgb {
    let hsl = Hsl::from_rgb(fill);
    let candidate = Hsl {
        h: hsl.h,
        s: hsl.s,
        l: (hsl.l + lightness_delta).clamp(0.0, 1.0),
    }
    .to_rgb();
    let foreground = preferred_foreground(candidate);
    if candidate.contrast(surface) >= MIN_CONTROL_CONTRAST
        && candidate.contrast(foreground) >= MIN_TEXT_CONTRAST
    {
        candidate
    } else {
        fill
    }
}

fn preferred_foreground(background: Rgb) -> Rgb {
    let dark = Rgb::new(0x0B, 0x0D, 0x10);
    let light = Rgb::new(0xFF, 0xFF, 0xFF);
    if dark.contrast(background) >= light.contrast(background) {
        dark
    } else {
        light
    }
}

fn ensure_contrast(color: Rgb, backgrounds: &[Rgb], minimum: f32) -> Rgb {
    let passes = |candidate: Rgb| {
        backgrounds
            .iter()
            .all(|background| candidate.contrast(*background) >= minimum + 0.01)
    };
    if passes(color) {
        return color;
    }
    let hsl = Hsl::from_rgb(color);
    let mut best: Option<(f32, Rgb)> = None;
    for step in 0..=200 {
        let lightness = step as f32 / 200.0;
        let candidate = Hsl {
            h: hsl.h,
            s: hsl.s,
            l: lightness,
        }
        .to_rgb();
        if passes(candidate) {
            let distance = (lightness - hsl.l).abs();
            if best.is_none_or(|(best_distance, _)| distance < best_distance) {
                best = Some((distance, candidate));
            }
        }
    }
    best.map(|(_, color)| color)
        .unwrap_or_else(|| preferred_foreground(backgrounds[0]))
}

fn mix(first: Rgb, second: Rgb, amount: f32) -> Rgb {
    let amount = amount.clamp(0.0, 1.0);
    let channel = |a: u8, b: u8| {
        (f32::from(a) + (f32::from(b) - f32::from(a)) * amount)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Rgb::new(
        channel(first.r, second.r),
        channel(first.g, second.g),
        channel(first.b, second.b),
    )
}

#[derive(Clone, Copy)]
struct Hsl {
    h: f32,
    s: f32,
    l: f32,
}

impl Hsl {
    fn from_rgb(color: Rgb) -> Self {
        let r = f32::from(color.r) / 255.0;
        let g = f32::from(color.g) / 255.0;
        let b = f32::from(color.b) / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        let l = (max + min) / 2.0;
        if delta <= f32::EPSILON {
            return Self { h: 0.0, s: 0.0, l };
        }
        let s = delta / (1.0 - (2.0 * l - 1.0).abs());
        let h = if max == r {
            60.0 * ((g - b) / delta).rem_euclid(6.0)
        } else if max == g {
            60.0 * ((b - r) / delta + 2.0)
        } else {
            60.0 * ((r - g) / delta + 4.0)
        };
        Self { h, s, l }
    }

    fn to_rgb(self) -> Rgb {
        let chroma = (1.0 - (2.0 * self.l - 1.0).abs()) * self.s;
        let sector = self.h.rem_euclid(360.0) / 60.0;
        let x = chroma * (1.0 - (sector % 2.0 - 1.0).abs());
        let (r, g, b) = match sector as u32 {
            0 => (chroma, x, 0.0),
            1 => (x, chroma, 0.0),
            2 => (0.0, chroma, x),
            3 => (0.0, x, chroma),
            4 => (x, 0.0, chroma),
            _ => (chroma, 0.0, x),
        };
        let m = self.l - chroma / 2.0;
        let byte = |value: f32| ((value + m).clamp(0.0, 1.0) * 255.0).round() as u8;
        Rgb::new(byte(r), byte(g), byte(b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_readable(resolved: &ResolvedAppearance, context: &str) {
        let p = resolved.palette;
        assert!(
            p.text.contrast(p.background) >= MIN_TEXT_CONTRAST,
            "{context}: body text on background"
        );
        assert!(
            p.text_muted.contrast(p.surface) >= MIN_TEXT_CONTRAST,
            "{context}: muted text on surface"
        );
        assert!(
            p.border.contrast(p.surface) >= MIN_CONTROL_CONTRAST,
            "{context}: control border"
        );
        assert!(
            p.accent.contrast(p.surface) >= MIN_CONTROL_CONTRAST,
            "{context}: accent against surface"
        );
        assert!(
            p.accent_foreground.contrast(p.accent) >= MIN_TEXT_CONTRAST,
            "{context}: primary button text"
        );
        assert!(
            p.accent_text.contrast(p.accent_subtle) >= MIN_TEXT_CONTRAST,
            "{context}: accent text on selected surface"
        );
        assert!(
            p.selection_foreground.contrast(p.selection) >= MIN_TEXT_CONTRAST,
            "{context}: selected row text"
        );
        assert!(
            p.focus.contrast(p.background) >= MIN_CONTROL_CONTRAST
                && p.focus.contrast(p.surface) >= MIN_CONTROL_CONTRAST,
            "{context}: focus ring"
        );
        for (name, fill, foreground, subtle) in [
            ("danger", p.danger, p.danger_foreground, p.danger_subtle),
            ("warning", p.warning, p.warning_foreground, p.warning_subtle),
            ("success", p.success, p.success_foreground, p.success_subtle),
        ] {
            assert!(
                fill.contrast(p.surface) >= MIN_TEXT_CONTRAST,
                "{context}: {name} text"
            );
            assert!(
                foreground.contrast(fill) >= MIN_TEXT_CONTRAST,
                "{context}: {name} button text"
            );
            assert!(
                fill.contrast(subtle) >= MIN_CONTROL_CONTRAST,
                "{context}: {name} indicator"
            );
        }
    }

    #[test]
    fn parses_and_formats_strict_rgb_hex() {
        assert_eq!(
            ColorHex::parse("#0a7fC3"),
            Some(ColorHex::from_rgb(0x0A, 0x7F, 0xC3))
        );
        assert_eq!(ColorHex::from_rgb(0x0A, 0x7F, 0xC3).to_string(), "#0A7FC3");
        for invalid in ["", "#fff", "#12345G", "12345678", "#-12345"] {
            assert_eq!(ColorHex::parse(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn every_palette_and_accent_combination_keeps_required_contrast() {
        let bases = [
            BasePalettePreference::Neutral,
            BasePalettePreference::Cool,
            BasePalettePreference::Warm,
            BasePalettePreference::Sage,
            BasePalettePreference::Custom(ColorHex::from_rgb(0, 0, 0)),
            BasePalettePreference::Custom(ColorHex::from_rgb(255, 255, 255)),
            BasePalettePreference::Custom(ColorHex::from_rgb(255, 0, 128)),
            BasePalettePreference::Custom(ColorHex::from_rgb(0, 255, 255)),
        ];
        let accents = [
            AccentPreference::System,
            AccentPreference::Preset(AccentPreset::Blue),
            AccentPreference::Preset(AccentPreset::Teal),
            AccentPreference::Preset(AccentPreset::Violet),
            AccentPreference::Preset(AccentPreset::Amber),
            AccentPreference::Preset(AccentPreset::Rose),
            AccentPreference::Custom(ColorHex::from_rgb(255, 255, 0)),
            AccentPreference::Custom(ColorHex::from_rgb(0, 0, 0)),
            AccentPreference::Custom(ColorHex::from_rgb(255, 255, 255)),
            AccentPreference::Custom(ColorHex::from_rgb(0, 180, 255)),
        ];
        for theme in [ThemePreference::Light, ThemePreference::Dark] {
            for base in bases {
                for accent in accents {
                    let settings = AppearanceSettings {
                        theme,
                        base_palette: base,
                        accent,
                        ..AppearanceSettings::default()
                    };
                    let resolved = settings.resolve(&SystemAppearance::default());
                    assert_readable(&resolved, &format!("{theme:?}/{base:?}/{accent:?}"));
                }
            }
        }
    }

    #[test]
    fn surface_presets_change_light_and_dark_tone_not_semantic_danger() {
        let system = SystemAppearance::default();
        let light = BasePalettePreference::Cool.seed().rgb();
        let warm = BasePalettePreference::Warm.seed().rgb();
        let cool_light = AppearanceSettings {
            base_palette: BasePalettePreference::Cool,
            theme: ThemePreference::Light,
            ..AppearanceSettings::default()
        }
        .resolve(&system);
        let warm_light = AppearanceSettings {
            base_palette: BasePalettePreference::Warm,
            theme: ThemePreference::Light,
            ..AppearanceSettings::default()
        }
        .resolve(&system);
        let cool_dark = AppearanceSettings {
            base_palette: BasePalettePreference::Cool,
            theme: ThemePreference::Dark,
            ..AppearanceSettings::default()
        }
        .resolve(&system);
        assert_ne!(cool_light.palette.background, warm_light.palette.background);
        assert_ne!(cool_light.palette.background, cool_dark.palette.background);
        assert_eq!(cool_light.palette.danger, warm_light.palette.danger);
        assert_ne!(light, warm);
    }

    #[test]
    fn custom_accent_preserves_readable_hue_and_reports_adjustment() {
        let settings = AppearanceSettings {
            theme: ThemePreference::Light,
            accent: AccentPreference::Custom(ColorHex::from_rgb(255, 248, 0)),
            ..AppearanceSettings::default()
        };
        let resolved = settings.resolve(&SystemAppearance::default());
        assert!(resolved.accent_adjusted);
        assert_ne!(resolved.requested_accent, resolved.resolved_accent);
        assert!(resolved.palette.accent.contrast(resolved.palette.surface) >= 3.0);
    }

    #[test]
    fn accent_never_replaces_danger_warning_or_success_colors() {
        let system = SystemAppearance::default();
        let accents = [
            AccentPreset::Blue,
            AccentPreset::Teal,
            AccentPreset::Violet,
            AccentPreset::Amber,
            AccentPreset::Rose,
        ]
        .map(AccentPreference::Preset)
        .into_iter()
        .chain([AccentPreference::Custom(ColorHex::from_rgb(200, 0, 60))]);
        for theme in [ThemePreference::Light, ThemePreference::Dark] {
            let mut status: Option<[Rgb; 6]> = None;
            for accent in accents.clone() {
                let palette = AppearanceSettings {
                    theme,
                    accent,
                    ..AppearanceSettings::default()
                }
                .resolve(&system)
                .palette;
                let current = [
                    palette.danger,
                    palette.danger_foreground,
                    palette.warning,
                    palette.warning_foreground,
                    palette.success,
                    palette.success_foreground,
                ];
                let expected = status.get_or_insert(current);
                assert_eq!(*expected, current, "{theme:?}/{accent:?}");
            }
        }
    }

    #[test]
    fn follows_system_theme_accent_and_motion() {
        let system = SystemAppearance {
            theme: SystemTheme::Dark,
            accent: ColorHex::from_rgb(200, 40, 80),
            animations_enabled: false,
            ..SystemAppearance::default()
        };
        let resolved = AppearanceSettings::default().resolve(&system);
        assert_eq!(resolved.theme, ResolvedTheme::Dark);
        assert_eq!(resolved.motion, EffectiveMotion::Off);
        assert!(resolved.requested_accent == system.accent);

        let explicit = AppearanceSettings {
            theme: ThemePreference::Light,
            motion: MotionPreference::Full,
            ..AppearanceSettings::default()
        }
        .resolve(&system);
        assert_eq!(explicit.theme, ResolvedTheme::Light);
        assert_eq!(explicit.motion, EffectiveMotion::Full);
    }

    #[test]
    fn motion_off_is_immediate_and_system_animation_maps_to_off() {
        let system_off = SystemAppearance {
            animations_enabled: false,
            ..SystemAppearance::default()
        };
        let levels = [
            (MotionPreference::System, system_off, EffectiveMotion::Off),
            (MotionPreference::Full, system_off, EffectiveMotion::Full),
            (
                MotionPreference::Reduced,
                SystemAppearance::default(),
                EffectiveMotion::Reduced,
            ),
            (
                MotionPreference::Off,
                SystemAppearance::default(),
                EffectiveMotion::Off,
            ),
        ];
        for (preference, system, expected) in levels {
            let resolved = AppearanceSettings {
                motion: preference,
                ..AppearanceSettings::default()
            }
            .resolve(&system);
            assert_eq!(resolved.motion, expected);
        }
    }

    #[test]
    fn material_requires_real_platform_support_and_transparency() {
        let supported = SystemAppearance {
            transparency_enabled: true,
            materials: MaterialCapabilities {
                acrylic_unavailable: None,
                mica_unavailable: None,
                mica_alt_unavailable: None,
            },
            ..SystemAppearance::default()
        };
        let system = AppearanceSettings::default().resolve(&supported);
        assert_eq!(system.material, EffectiveWindowMaterial::Mica);
        assert_eq!(system.material_fallback, None);

        let solid = AppearanceSettings {
            material: WindowMaterialPreference::Solid,
            ..AppearanceSettings::default()
        }
        .resolve(&supported);
        assert_eq!(solid.material, EffectiveWindowMaterial::Solid);

        let disabled = SystemAppearance {
            transparency_enabled: false,
            ..supported
        };
        let fallback = AppearanceSettings {
            material: WindowMaterialPreference::Mica,
            ..AppearanceSettings::default()
        }
        .resolve(&disabled);
        assert_eq!(fallback.material, EffectiveWindowMaterial::Solid);
        assert_eq!(
            fallback.material_fallback,
            Some(MaterialUnavailableReason::TransparencyDisabled)
        );

        let win10 = SystemAppearance {
            materials: MaterialCapabilities {
                acrylic_unavailable: None,
                mica_unavailable: Some(MaterialUnavailableReason::UnsupportedWindowsVersion),
                mica_alt_unavailable: Some(MaterialUnavailableReason::UnsupportedWindowsVersion),
            },
            ..supported
        };
        let fallback = AppearanceSettings::default().resolve(&win10);
        assert_eq!(fallback.material, EffectiveWindowMaterial::Solid);
        assert_eq!(
            fallback.material_fallback,
            Some(MaterialUnavailableReason::UnsupportedWindowsVersion)
        );

        // A permanently unsupported platform is reported even when
        // transparency is also off, so the explanation stays actionable.
        let win10_translucent_off = SystemAppearance {
            transparency_enabled: false,
            ..win10
        };
        assert_eq!(
            mica_unavailable_reason(&win10_translucent_off),
            Some(MaterialUnavailableReason::UnsupportedWindowsVersion)
        );

        let acrylic = AppearanceSettings {
            material: WindowMaterialPreference::Acrylic,
            ..AppearanceSettings::default()
        }
        .resolve(&win10);
        assert_eq!(acrylic.material, EffectiveWindowMaterial::Acrylic);
        assert_eq!(acrylic.material_fallback, None);

        let mica_alt = AppearanceSettings {
            material: WindowMaterialPreference::MicaAlt,
            ..AppearanceSettings::default()
        }
        .resolve(&supported);
        assert_eq!(mica_alt.material, EffectiveWindowMaterial::MicaAlt);
        assert!(mica_alt.mica_alt_available);

        let mica_alt_on_win10 = AppearanceSettings {
            material: WindowMaterialPreference::MicaAlt,
            ..AppearanceSettings::default()
        }
        .resolve(&win10);
        assert_eq!(mica_alt_on_win10.material, EffectiveWindowMaterial::Solid);
        assert_eq!(
            mica_alt_on_win10.material_fallback,
            Some(MaterialUnavailableReason::UnsupportedWindowsVersion)
        );
    }

    #[test]
    fn high_contrast_overrides_custom_colors_and_material() {
        let system = SystemAppearance {
            transparency_enabled: true,
            materials: MaterialCapabilities {
                acrylic_unavailable: None,
                mica_unavailable: None,
                mica_alt_unavailable: None,
            },
            high_contrast: Some(SystemHighContrastColors::default()),
            ..SystemAppearance::default()
        };
        let resolved = AppearanceSettings {
            theme: ThemePreference::Dark,
            base_palette: BasePalettePreference::Warm,
            accent: AccentPreference::Preset(AccentPreset::Rose),
            material: WindowMaterialPreference::Mica,
            ..AppearanceSettings::default()
        }
        .resolve(&system);
        assert!(resolved.high_contrast);
        assert_eq!(resolved.palette.background, Rgb::new(0, 0, 0));
        assert_eq!(resolved.palette.text, Rgb::new(255, 255, 255));
        assert_eq!(resolved.palette.accent, Rgb::new(255, 255, 0));
        assert_eq!(
            resolved.palette.selection_foreground,
            SystemHighContrastColors::default().highlight_text
        );
        assert_readable(&resolved, "high contrast");
        assert_eq!(resolved.material, EffectiveWindowMaterial::Solid);
        assert_eq!(
            resolved.material_fallback,
            Some(MaterialUnavailableReason::HighContrast)
        );
    }

    #[test]
    fn gradient_pattern_resolves_and_high_contrast_forces_solid() {
        let settings = AppearanceSettings {
            surface_pattern: SurfacePattern::Gradient,
            ..AppearanceSettings::default()
        };
        let resolved = settings.resolve(&SystemAppearance::default());
        assert_eq!(resolved.surface_pattern, SurfacePattern::Gradient);

        let high_contrast = SystemAppearance {
            high_contrast: Some(SystemHighContrastColors::default()),
            ..SystemAppearance::default()
        };
        let resolved = settings.resolve(&high_contrast);
        assert_eq!(resolved.surface_pattern, SurfacePattern::Solid);
        assert!(resolved.material == EffectiveWindowMaterial::Solid);
    }
}
