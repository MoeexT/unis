//! Persistent user-interface preferences and their safe bounds.

use serde::{Deserialize, Serialize};

use crate::appearance::{
    AccentPreference, AppearanceSettings, BasePalettePreference, MotionPreference, ThemePreference,
    WindowMaterialPreference,
};

pub const NAME_COLUMN_DEFAULT_WIDTH: u16 = 260;
pub const NAME_COLUMN_MIN_WIDTH: u16 = 160;
pub const NAME_COLUMN_MAX_WIDTH: u16 = 600;
pub const PUBLISHER_COLUMN_DEFAULT_WIDTH: u16 = 180;
pub const PUBLISHER_COLUMN_MIN_WIDTH: u16 = 100;
pub const PUBLISHER_COLUMN_MAX_WIDTH: u16 = 480;
pub const VERSION_COLUMN_DEFAULT_WIDTH: u16 = 100;
pub const VERSION_COLUMN_MIN_WIDTH: u16 = 72;
pub const VERSION_COLUMN_MAX_WIDTH: u16 = 320;
pub const SIZE_COLUMN_DEFAULT_WIDTH: u16 = 92;
pub const SIZE_COLUMN_MIN_WIDTH: u16 = 72;
pub const SIZE_COLUMN_MAX_WIDTH: u16 = 320;
pub const INSTALL_DATE_COLUMN_DEFAULT_WIDTH: u16 = 112;
pub const INSTALL_DATE_COLUMN_MIN_WIDTH: u16 = 88;
pub const INSTALL_DATE_COLUMN_MAX_WIDTH: u16 = 400;

/// Interface language stored in the settings file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppLanguage {
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en")]
    En,
}

/// Saved width of every fixed inventory column, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColumnWidths {
    pub name: u16,
    pub publisher: u16,
    pub version: u16,
    pub size: u16,
    pub install_date: u16,
}

impl Default for ColumnWidths {
    fn default() -> Self {
        Self {
            name: NAME_COLUMN_DEFAULT_WIDTH,
            publisher: PUBLISHER_COLUMN_DEFAULT_WIDTH,
            version: VERSION_COLUMN_DEFAULT_WIDTH,
            size: SIZE_COLUMN_DEFAULT_WIDTH,
            install_date: INSTALL_DATE_COLUMN_DEFAULT_WIDTH,
        }
    }
}

impl ColumnWidths {
    /// Clamp every width so a damaged or hand-edited file cannot break layout.
    pub fn clamped(self) -> Self {
        Self {
            name: self
                .name
                .clamp(NAME_COLUMN_MIN_WIDTH, NAME_COLUMN_MAX_WIDTH),
            publisher: self
                .publisher
                .clamp(PUBLISHER_COLUMN_MIN_WIDTH, PUBLISHER_COLUMN_MAX_WIDTH),
            version: self
                .version
                .clamp(VERSION_COLUMN_MIN_WIDTH, VERSION_COLUMN_MAX_WIDTH),
            size: self
                .size
                .clamp(SIZE_COLUMN_MIN_WIDTH, SIZE_COLUMN_MAX_WIDTH),
            install_date: self
                .install_date
                .clamp(INSTALL_DATE_COLUMN_MIN_WIDTH, INSTALL_DATE_COLUMN_MAX_WIDTH),
        }
    }

    pub fn from_array(widths: [u16; 5]) -> Self {
        Self {
            name: widths[0],
            publisher: widths[1],
            version: widths[2],
            size: widths[3],
            install_date: widths[4],
        }
    }

    pub fn to_array(self) -> [u16; 5] {
        [
            self.name,
            self.publisher,
            self.version,
            self.size,
            self.install_date,
        ]
    }
}

/// User-visible settings persisted in `%APPDATA%\unis\settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    /// `None` keeps the startup default (`UNIS_LANG` or zh-CN).
    pub language: Option<AppLanguage>,
    pub theme: ThemePreference,
    pub base_palette: BasePalettePreference,
    pub accent: AccentPreference,
    pub material: WindowMaterialPreference,
    pub motion: MotionPreference,
    pub include_system_and_updates: bool,
    pub column_widths: ColumnWidths,
}

impl UiSettings {
    pub fn normalized(mut self) -> Self {
        self.column_widths = self.column_widths.clamped();
        self
    }

    pub fn appearance(&self) -> AppearanceSettings {
        AppearanceSettings {
            theme: self.theme,
            base_palette: self.base_palette,
            accent: self.accent,
            material: self.material,
            motion: self.motion,
        }
    }

    pub fn set_appearance(&mut self, appearance: AppearanceSettings) {
        self.theme = appearance.theme;
        self.base_palette = appearance.base_palette;
        self.accent = appearance.accent;
        self.material = appearance.material;
        self.motion = appearance.motion;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_stable_and_clamped() {
        let defaults = UiSettings::default();
        assert_eq!(defaults.language, None);
        assert_eq!(defaults.theme, ThemePreference::System);
        assert!(!defaults.include_system_and_updates);
        assert_eq!(defaults.column_widths.to_array(), [260, 180, 100, 92, 112]);

        let too_small = ColumnWidths::from_array([0, 1, 2, 3, 4]).clamped();
        assert_eq!(too_small.to_array(), [160, 100, 72, 72, 88]);
        let too_large = ColumnWidths::from_array([u16::MAX; 5]).clamped();
        assert_eq!(too_large.to_array(), [600, 480, 320, 320, 400]);
    }

    #[test]
    fn settings_round_trip_as_json() {
        let settings = UiSettings {
            language: Some(AppLanguage::En),
            theme: ThemePreference::Dark,
            include_system_and_updates: true,
            column_widths: ColumnWidths::from_array([300, 200, 120, 110, 140]),
            ..UiSettings::default()
        };
        let json = serde_json::to_string(&settings).expect("serialize");
        let value: serde_json::Value = serde_json::from_str(&json).expect("valid json");
        assert_eq!(value["language"], "en");
        assert_eq!(value["theme"], "dark");
        let parsed: UiSettings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed, settings);
    }

    #[test]
    fn partial_json_uses_defaults_for_missing_fields() {
        let parsed: UiSettings =
            serde_json::from_str(r#"{"theme":"light","column_widths":{"name":320}}"#)
                .expect("parse partial settings");
        assert_eq!(parsed.theme, ThemePreference::Light);
        assert_eq!(parsed.column_widths.name, 320);
        assert_eq!(
            parsed.column_widths.publisher,
            PUBLISHER_COLUMN_DEFAULT_WIDTH
        );
        assert_eq!(parsed.language, None);
        assert!(!parsed.include_system_and_updates);
    }

    #[test]
    fn normalizes_widths_but_keeps_other_preferences() {
        let settings = UiSettings {
            theme: ThemePreference::Dark,
            column_widths: ColumnWidths::from_array([999, 1, 100, 92, 112]),
            ..UiSettings::default()
        }
        .normalized();
        assert_eq!(settings.theme, ThemePreference::Dark);
        assert_eq!(settings.column_widths.name, NAME_COLUMN_MAX_WIDTH);
        assert_eq!(settings.column_widths.publisher, PUBLISHER_COLUMN_MIN_WIDTH);
    }
}
