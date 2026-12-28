//! Persistent user-interface preferences and their safe bounds.

use serde::{Deserialize, Serialize};

use crate::appearance::{
    AccentPreference, AppearanceSettings, BasePalettePreference, MotionPreference, SurfacePattern,
    ThemePreference, WindowMaterialPreference,
};

pub const SETTINGS_SCHEMA_VERSION: u32 = 2;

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

pub const DETAILS_PANE_DEFAULT_WIDTH: u16 = 312;
pub const DETAILS_PANE_MIN_WIDTH: u16 = 240;
pub const DETAILS_PANE_MAX_WIDTH: u16 = 560;

pub const UNINSTALL_TIMEOUT_DEFAULT_SECS: u32 = 30 * 60;
pub const UNINSTALL_TIMEOUT_MIN_SECS: u32 = 60;
pub const UNINSTALL_TIMEOUT_MAX_SECS: u32 = 4 * 60 * 60;

pub const BACKUP_RETENTION_DEFAULT_DAYS: u16 = 30;
pub const BACKUP_WARN_DEFAULT_MB: u32 = 1024;

pub const WINDOW_MIN_WIDTH: u32 = 900;
pub const WINDOW_MIN_HEIGHT: u32 = 560;
pub const WINDOW_MAX_WIDTH: u32 = 7680;
pub const WINDOW_MAX_HEIGHT: u32 = 4320;

const MAX_EXCLUSION_ITEMS: usize = 512;
const MAX_PORTABLE_ROOTS: usize = 64;
const MAX_DISMISSED_REAPPEARANCES: usize = 256;

/// Interface language stored in the settings file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppLanguage {
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en")]
    En,
    #[serde(rename = "zh-TW")]
    ZhTw,
}

/// Top-level tab opened when unis launches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StartupPage {
    #[default]
    Software,
    StoreApps,
    SystemComponents,
    Updates,
    History,
}

/// Release channel checked by the in-app updater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Rc,
    Nightly,
}

/// Minimum severity written to local rotated diagnostic logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiagnosticLogLevel {
    Error,
    Warn,
    #[default]
    Info,
    Debug,
}

/// Persisted logical window placement restored across launches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPlacement {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

impl Default for WindowPlacement {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 1200,
            height: 760,
            maximized: false,
        }
    }
}

impl WindowPlacement {
    pub fn clamped(self) -> Self {
        Self {
            x: self.x.clamp(-16_384, 16_384),
            y: self.y.clamp(-16_384, 16_384),
            width: self.width.clamp(WINDOW_MIN_WIDTH, WINDOW_MAX_WIDTH),
            height: self.height.clamp(WINDOW_MIN_HEIGHT, WINDOW_MAX_HEIGHT),
            maximized: self.maximized,
        }
    }
}

/// Which optional columns are shown in the installed-apps table.
/// The Name column is always displayed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VisibleColumns {
    pub publisher: bool,
    pub version: bool,
    pub size: bool,
    pub install_date: bool,
}

impl Default for VisibleColumns {
    fn default() -> Self {
        Self {
            publisher: true,
            version: true,
            size: true,
            install_date: true,
        }
    }
}

/// User-managed exclusions suppressed during leftover scanning.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LeftoverExclusions {
    pub paths: Vec<String>,
    pub registry_keys: Vec<String>,
    pub app_ids: Vec<String>,
}

impl LeftoverExclusions {
    pub fn normalized(mut self) -> Self {
        self.paths = normalize_string_list(self.paths, MAX_EXCLUSION_ITEMS);
        self.registry_keys = normalize_string_list(self.registry_keys, MAX_EXCLUSION_ITEMS);
        self.app_ids = normalize_string_list(self.app_ids, MAX_EXCLUSION_ITEMS);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.registry_keys.is_empty() && self.app_ids.is_empty()
    }

    pub fn total_count(&self) -> usize {
        self.paths.len() + self.registry_keys.len() + self.app_ids.len()
    }
}

/// Explicit opt-in switches for high-risk actions (all off by default).
/// Structural OS root protections and reparse-point bans can never be disabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HighRiskSettings {
    pub allow_system_components: bool,
    pub allow_non_allowlisted_paths: bool,
    pub allow_process_termination: bool,
    pub allow_appx_removal: bool,
}

/// Optional Windows shell and PATH integrations (all off by default, reversible).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IntegrationSettings {
    pub cli_on_path: bool,
    pub explorer_context_menu: bool,
}

/// In-app update check preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    pub auto_check: bool,
    pub channel: UpdateChannel,
    /// Download URL route: an HTTPS mirror base or a GitHub acceleration prefix.
    pub mirror_or_proxy: Option<String>,
    /// Optional HTTP/HTTPS proxy used for update requests, independent of the route.
    pub proxy: Option<String>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            auto_check: true,
            channel: UpdateChannel::Stable,
            mirror_or_proxy: None,
            proxy: None,
        }
    }
}

impl UpdateSettings {
    pub fn normalized(mut self) -> Self {
        self.mirror_or_proxy = self
            .mirror_or_proxy
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty() && value.len() <= 512);
        self.proxy = self
            .proxy
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty() && value.len() <= 512);
        if self.proxy.is_none()
            && let Some(raw) = self.mirror_or_proxy.clone()
            && let Ok(Some(route)) = crate::updater::normalize_update_route(&raw)
            && let Some(proxy) = route.strip_prefix("proxy:")
        {
            self.proxy = Some(proxy.to_string());
            self.mirror_or_proxy = None;
        }
        self
    }
}

/// Local diagnostic logging and graphics fallback preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagnosticsSettings {
    pub log_level: DiagnosticLogLevel,
    pub redact_paths_in_reports: bool,
    pub force_software_rendering: bool,
}

impl Default for DiagnosticsSettings {
    fn default() -> Self {
        Self {
            log_level: DiagnosticLogLevel::Info,
            redact_paths_in_reports: true,
            force_software_rendering: false,
        }
    }
}

/// Optional read-only intelligence & heuristic hints (all safe and read-only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IntelligenceSettings {
    pub background_disk_sizing: bool,
    pub silent_switch_hints: bool,
    pub semantic_leftover_hints: bool,
    pub reappearance_alerts: bool,
    pub install_cohort_hints: bool,
    pub dismissed_reappearances: Vec<String>,
    pub sweep_include_firewall_rules: bool,
    pub sweep_skip_offline_drives: bool,
    pub slim_include_config_by_default: bool,
}

impl Default for IntelligenceSettings {
    fn default() -> Self {
        Self {
            background_disk_sizing: true,
            silent_switch_hints: true,
            semantic_leftover_hints: true,
            reappearance_alerts: true,
            install_cohort_hints: true,
            dismissed_reappearances: Vec::new(),
            sweep_include_firewall_rules: false,
            sweep_skip_offline_drives: true,
            slim_include_config_by_default: false,
        }
    }
}

impl IntelligenceSettings {
    pub fn normalized(mut self) -> Self {
        self.dismissed_reappearances =
            normalize_string_list(self.dismissed_reappearances, MAX_DISMISSED_REAPPEARANCES);
        self
    }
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    pub schema_version: u32,
    /// `None` keeps the startup default (`UNIS_LANG` or zh-CN).
    pub language: Option<AppLanguage>,
    pub theme: ThemePreference,
    pub base_palette: BasePalettePreference,
    pub surface_pattern: SurfacePattern,
    pub accent: AccentPreference,
    pub material: WindowMaterialPreference,
    pub motion: MotionPreference,
    pub include_system_and_updates: bool,
    pub column_widths: ColumnWidths,
    pub startup_page: StartupPage,
    pub remember_window_placement: bool,
    pub window_placement: Option<WindowPlacement>,
    pub single_instance: bool,
    pub details_pane_width: u16,
    pub details_pane_visible: bool,
    pub visible_columns: VisibleColumns,
    pub confirm_delete_shortcut: bool,
    pub uninstall_timeout_secs: u32,
    pub auto_scan_after_uninstall: bool,
    pub default_backup_before_cleanup: bool,
    pub backup_retention_days: u16,
    pub backup_warn_mb: u32,
    pub exclusions: LeftoverExclusions,
    pub custom_rules_path: Option<String>,
    pub high_risk: HighRiskSettings,
    pub integration: IntegrationSettings,
    pub updates: UpdateSettings,
    pub diagnostics: DiagnosticsSettings,
    pub intelligence: IntelligenceSettings,
    pub portable_roots: Vec<String>,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            language: None,
            theme: ThemePreference::default(),
            base_palette: BasePalettePreference::default(),
            surface_pattern: SurfacePattern::default(),
            accent: AccentPreference::default(),
            material: WindowMaterialPreference::default(),
            motion: MotionPreference::default(),
            include_system_and_updates: false,
            column_widths: ColumnWidths::default(),
            startup_page: StartupPage::default(),
            remember_window_placement: true,
            window_placement: None,
            single_instance: true,
            details_pane_width: DETAILS_PANE_DEFAULT_WIDTH,
            details_pane_visible: true,
            visible_columns: VisibleColumns::default(),
            confirm_delete_shortcut: true,
            uninstall_timeout_secs: UNINSTALL_TIMEOUT_DEFAULT_SECS,
            auto_scan_after_uninstall: true,
            default_backup_before_cleanup: true,
            backup_retention_days: BACKUP_RETENTION_DEFAULT_DAYS,
            backup_warn_mb: BACKUP_WARN_DEFAULT_MB,
            exclusions: LeftoverExclusions::default(),
            custom_rules_path: None,
            high_risk: HighRiskSettings::default(),
            integration: IntegrationSettings::default(),
            updates: UpdateSettings::default(),
            diagnostics: DiagnosticsSettings::default(),
            intelligence: IntelligenceSettings::default(),
            portable_roots: Vec::new(),
        }
    }
}

impl UiSettings {
    /// Normalize bounds and migrate older schema versions idempotently.
    pub fn normalized(mut self) -> Self {
        self.schema_version = SETTINGS_SCHEMA_VERSION;
        self.column_widths = self.column_widths.clamped();
        self.window_placement = self.window_placement.map(WindowPlacement::clamped);
        self.details_pane_width = self
            .details_pane_width
            .clamp(DETAILS_PANE_MIN_WIDTH, DETAILS_PANE_MAX_WIDTH);
        self.uninstall_timeout_secs = self
            .uninstall_timeout_secs
            .clamp(UNINSTALL_TIMEOUT_MIN_SECS, UNINSTALL_TIMEOUT_MAX_SECS);
        self.backup_retention_days = self.backup_retention_days.min(3650);
        self.backup_warn_mb = self.backup_warn_mb.min(1024 * 1024);
        self.exclusions = self.exclusions.normalized();
        self.custom_rules_path = self
            .custom_rules_path
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty() && value.len() <= 1024);
        self.updates = self.updates.normalized();
        self.intelligence = self.intelligence.normalized();
        self.portable_roots = normalize_string_list(self.portable_roots, MAX_PORTABLE_ROOTS);
        self
    }

    pub fn appearance(&self) -> AppearanceSettings {
        AppearanceSettings {
            theme: self.theme,
            base_palette: self.base_palette,
            surface_pattern: self.surface_pattern,
            accent: self.accent,
            material: self.material,
            motion: self.motion,
        }
    }

    pub fn set_appearance(&mut self, appearance: AppearanceSettings) {
        self.theme = appearance.theme;
        self.base_palette = appearance.base_palette;
        self.surface_pattern = appearance.surface_pattern;
        self.accent = appearance.accent;
        self.material = appearance.material;
        self.motion = appearance.motion;
    }
}

fn normalize_string_list(values: Vec<String>, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    for raw in values {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.len() > 1024 {
            continue;
        }
        if out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
        {
            continue;
        }
        out.push(trimmed.to_string());
        if out.len() >= limit {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_stable_and_clamped() {
        let defaults = UiSettings::default();
        assert_eq!(defaults.schema_version, SETTINGS_SCHEMA_VERSION);
        assert_eq!(defaults.language, None);
        assert_eq!(defaults.theme, ThemePreference::System);
        assert!(!defaults.include_system_and_updates);
        assert_eq!(defaults.column_widths.to_array(), [260, 180, 100, 92, 112]);
        assert!(defaults.remember_window_placement);
        assert!(defaults.single_instance);
        assert!(defaults.confirm_delete_shortcut);
        assert_eq!(
            defaults.uninstall_timeout_secs,
            UNINSTALL_TIMEOUT_DEFAULT_SECS
        );
        assert!(defaults.auto_scan_after_uninstall);
        assert!(defaults.default_backup_before_cleanup);
        assert!(!defaults.high_risk.allow_system_components);
        assert!(!defaults.high_risk.allow_non_allowlisted_paths);
        assert!(!defaults.high_risk.allow_process_termination);
        assert!(!defaults.high_risk.allow_appx_removal);
        assert!(!defaults.integration.cli_on_path);
        assert!(!defaults.integration.explorer_context_menu);
        assert!(defaults.updates.auto_check);
        assert_eq!(defaults.updates.channel, UpdateChannel::Stable);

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
            startup_page: StartupPage::History,
            window_placement: Some(WindowPlacement {
                x: 120,
                y: 80,
                width: 1400,
                height: 860,
                maximized: true,
            }),
            high_risk: HighRiskSettings {
                allow_system_components: true,
                allow_non_allowlisted_paths: false,
                allow_process_termination: true,
                allow_appx_removal: false,
            },
            ..UiSettings::default()
        };
        let json = serde_json::to_string(&settings).expect("serialize");
        let value: serde_json::Value = serde_json::from_str(&json).expect("valid json");
        assert_eq!(value["language"], "en");
        assert_eq!(value["theme"], "dark");
        assert_eq!(value["startup_page"], "history");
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
        assert!(parsed.remember_window_placement);
        assert!(parsed.default_backup_before_cleanup);
    }

    #[test]
    fn normalizes_bounds_and_deduplicates_lists() {
        let settings = UiSettings {
            theme: ThemePreference::Dark,
            column_widths: ColumnWidths::from_array([999, 1, 100, 92, 112]),
            details_pane_width: 9999,
            uninstall_timeout_secs: 5,
            window_placement: Some(WindowPlacement {
                x: 999_999,
                y: -999_999,
                width: 100,
                height: 99_999,
                maximized: false,
            }),
            exclusions: LeftoverExclusions {
                paths: vec![
                    " C:\\Tools\\Keep ".to_string(),
                    "c:\\tools\\keep".to_string(),
                    "   ".to_string(),
                ],
                registry_keys: Vec::new(),
                app_ids: Vec::new(),
            },
            ..UiSettings::default()
        }
        .normalized();
        assert_eq!(settings.theme, ThemePreference::Dark);
        assert_eq!(settings.column_widths.name, NAME_COLUMN_MAX_WIDTH);
        assert_eq!(settings.column_widths.publisher, PUBLISHER_COLUMN_MIN_WIDTH);
        assert_eq!(settings.details_pane_width, DETAILS_PANE_MAX_WIDTH);
        assert_eq!(settings.uninstall_timeout_secs, UNINSTALL_TIMEOUT_MIN_SECS);
        let wp = settings.window_placement.expect("placement");
        assert_eq!(wp.width, WINDOW_MIN_WIDTH);
        assert_eq!(wp.height, WINDOW_MAX_HEIGHT);
        assert_eq!(settings.exclusions.paths, vec!["C:\\Tools\\Keep"]);
    }
}
