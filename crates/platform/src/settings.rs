//! Persistent user-interface settings stored in the roaming application data.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use unis_core::{
    AccentPreference, AppLanguage, BasePalettePreference, ColumnWidths, DiagnosticsSettings,
    HighRiskSettings, IntegrationSettings, IntelligenceSettings, LeftoverExclusions,
    MotionPreference, StartupPage, SurfacePattern, ThemePreference, UiSettings, UpdateSettings,
    VisibleColumns, WindowMaterialPreference, WindowPlacement,
};

use crate::PlatformError;

const MAX_SETTINGS_BYTES: u64 = 64 * 1024;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Read, persist, and reset interface preferences.
pub trait SettingsStore: Send + Sync {
    fn load(&self) -> Result<UiSettings, PlatformError>;
    fn save(&self, settings: &UiSettings) -> Result<(), PlatformError>;
    fn reset(&self) -> Result<(), PlatformError>;
}

/// Return `%APPDATA%\unis\settings.json`, or the sandboxed settings file.
pub fn default_settings_path() -> Option<PathBuf> {
    settings_path_with(
        std::env::var_os("UNIS_SANDBOX_ROOT").as_deref(),
        std::env::var_os("APPDATA").as_deref(),
    )
}

/// Pure path-resolution helper used by production code and tests.
pub fn settings_path_with(
    sandbox_root: Option<&OsStr>,
    roaming_app_data: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(root) = sandbox_root.filter(|value| !value.is_empty()) {
        return Some(Path::new(root).join("settings.json"));
    }
    roaming_app_data
        .filter(|value| !value.is_empty())
        .map(|base| Path::new(base).join("unis").join("settings.json"))
}

/// File-backed settings store with tolerant reads and atomic replacement.
#[derive(Debug, Clone)]
pub struct FileSettingsStore {
    path: PathBuf,
}

impl FileSettingsStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn standard() -> Result<Self, PlatformError> {
        default_settings_path()
            .map(Self::new)
            .ok_or(PlatformError::SettingsUnavailable)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl SettingsStore for FileSettingsStore {
    fn load(&self) -> Result<UiSettings, PlatformError> {
        let metadata = match fs::symlink_metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(UiSettings::default());
            }
            Err(_) => return Err(PlatformError::SettingsIo),
        };
        if !metadata.is_file() || is_reparse_point(&metadata) || metadata.len() > MAX_SETTINGS_BYTES
        {
            return Ok(UiSettings::default());
        }
        let file = match fs::File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(UiSettings::default());
            }
            Err(_) => return Err(PlatformError::SettingsIo),
        };
        let mut bytes = Vec::new();
        if file
            .take(MAX_SETTINGS_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            return Err(PlatformError::SettingsIo);
        }
        if bytes.len() as u64 > MAX_SETTINGS_BYTES {
            return Ok(UiSettings::default());
        }
        Ok(parse_settings(&bytes))
    }

    fn save(&self, settings: &UiSettings) -> Result<(), PlatformError> {
        let bytes = serde_json::to_vec_pretty(&settings.clone().normalized())
            .map_err(|_| PlatformError::SettingsIo)?;
        let parent = self
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .ok_or(PlatformError::SettingsUnavailable)?;
        fs::create_dir_all(parent).map_err(|_| PlatformError::SettingsIo)?;
        match fs::symlink_metadata(&self.path) {
            Ok(metadata) => {
                if !metadata.is_file() || is_reparse_point(&metadata) {
                    return Err(PlatformError::SettingsIo);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(PlatformError::SettingsIo),
        }
        let file_name = self
            .path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or(PlatformError::SettingsUnavailable)?;
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temp = parent.join(format!(
            ".{file_name}.{}.{sequence}.tmp",
            std::process::id()
        ));
        let write_result = (|| -> io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            file.write_all(&bytes)?;
            file.write_all(b"\n")?;
            file.sync_all()
        })();
        if write_result.is_err() {
            let _ = fs::remove_file(&temp);
            return Err(PlatformError::SettingsIo);
        }
        if fs::rename(&temp, &self.path).is_err() {
            let _ = fs::remove_file(&temp);
            return Err(PlatformError::SettingsIo);
        }
        Ok(())
    }

    fn reset(&self) -> Result<(), PlatformError> {
        match fs::symlink_metadata(&self.path) {
            Ok(metadata) => {
                if !metadata.is_file() || is_reparse_point(&metadata) {
                    return Err(PlatformError::SettingsIo);
                }
                match fs::remove_file(&self.path) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                    Err(_) => Err(PlatformError::SettingsIo),
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(PlatformError::SettingsIo),
        }
    }
}

fn parse_settings(bytes: &[u8]) -> UiSettings {
    let Ok(raw_value) = serde_json::from_slice::<Value>(bytes) else {
        return UiSettings::default();
    };
    let migrated = unis_core::migrate_settings_json(raw_value);
    let value = migrated.value;
    let Some(object) = value.as_object() else {
        return UiSettings::default();
    };
    let mut settings = UiSettings::default();
    if let Some(language) = object
        .get("language")
        .and_then(|value| serde_json::from_value::<AppLanguage>(value.clone()).ok())
    {
        settings.language = Some(language);
    }
    if let Some(theme) = object
        .get("theme")
        .and_then(|value| serde_json::from_value::<ThemePreference>(value.clone()).ok())
    {
        settings.theme = theme;
    }
    if let Some(base_palette) = object
        .get("base_palette")
        .and_then(|value| serde_json::from_value::<BasePalettePreference>(value.clone()).ok())
    {
        settings.base_palette = base_palette;
    }
    if let Some(surface_pattern) = object
        .get("surface_pattern")
        .and_then(|value| serde_json::from_value::<SurfacePattern>(value.clone()).ok())
    {
        settings.surface_pattern = surface_pattern;
    }
    if let Some(accent) = object
        .get("accent")
        .and_then(|value| serde_json::from_value::<AccentPreference>(value.clone()).ok())
    {
        settings.accent = accent;
    }
    if let Some(material) = object
        .get("material")
        .and_then(|value| serde_json::from_value::<WindowMaterialPreference>(value.clone()).ok())
    {
        settings.material = material;
    }
    if let Some(motion) = object
        .get("motion")
        .and_then(|value| serde_json::from_value::<MotionPreference>(value.clone()).ok())
    {
        settings.motion = motion;
    }
    if let Some(include) = object
        .get("include_system_and_updates")
        .and_then(Value::as_bool)
    {
        settings.include_system_and_updates = include;
    }
    if let Some(widths) = object.get("column_widths").and_then(Value::as_object) {
        let fallback = ColumnWidths::default();
        settings.column_widths = ColumnWidths {
            name: width_value(widths.get("name"), fallback.name),
            publisher: width_value(widths.get("publisher"), fallback.publisher),
            version: width_value(widths.get("version"), fallback.version),
            size: width_value(widths.get("size"), fallback.size),
            install_date: width_value(widths.get("install_date"), fallback.install_date),
        };
    }
    if let Some(page) = object
        .get("startup_page")
        .and_then(|value| serde_json::from_value::<StartupPage>(value.clone()).ok())
    {
        settings.startup_page = page;
    }
    if let Some(flag) = object
        .get("remember_window_placement")
        .and_then(Value::as_bool)
    {
        settings.remember_window_placement = flag;
    }
    if let Some(wp) = object
        .get("window_placement")
        .and_then(|value| serde_json::from_value::<WindowPlacement>(value.clone()).ok())
    {
        settings.window_placement = Some(wp);
    }
    if let Some(flag) = object.get("single_instance").and_then(Value::as_bool) {
        settings.single_instance = flag;
    }
    if let Some(width) = object.get("details_pane_width").and_then(Value::as_u64) {
        settings.details_pane_width = width.min(u64::from(u16::MAX)) as u16;
    }
    if let Some(flag) = object.get("details_pane_visible").and_then(Value::as_bool) {
        settings.details_pane_visible = flag;
    }
    if let Some(cols) = object
        .get("visible_columns")
        .and_then(|value| serde_json::from_value::<VisibleColumns>(value.clone()).ok())
    {
        settings.visible_columns = cols;
    }
    if let Some(flag) = object
        .get("confirm_delete_shortcut")
        .and_then(Value::as_bool)
    {
        settings.confirm_delete_shortcut = flag;
    }
    if let Some(secs) = object.get("uninstall_timeout_secs").and_then(Value::as_u64) {
        settings.uninstall_timeout_secs = secs.min(u64::from(u32::MAX)) as u32;
    }
    if let Some(flag) = object
        .get("auto_scan_after_uninstall")
        .and_then(Value::as_bool)
    {
        settings.auto_scan_after_uninstall = flag;
    }
    if let Some(flag) = object
        .get("default_backup_before_cleanup")
        .and_then(Value::as_bool)
    {
        settings.default_backup_before_cleanup = flag;
    }
    if let Some(days) = object.get("backup_retention_days").and_then(Value::as_u64) {
        settings.backup_retention_days = days.min(u64::from(u16::MAX)) as u16;
    }
    if let Some(mb) = object.get("backup_warn_mb").and_then(Value::as_u64) {
        settings.backup_warn_mb = mb.min(u64::from(u32::MAX)) as u32;
    }
    if let Some(exclusions) = object
        .get("exclusions")
        .and_then(|value| serde_json::from_value::<LeftoverExclusions>(value.clone()).ok())
    {
        settings.exclusions = exclusions;
    }
    if let Some(path) = object.get("custom_rules_path").and_then(Value::as_str) {
        settings.custom_rules_path = Some(path.to_string());
    }
    if let Some(high_risk) = object
        .get("high_risk")
        .and_then(|value| serde_json::from_value::<HighRiskSettings>(value.clone()).ok())
    {
        settings.high_risk = high_risk;
    }
    if let Some(integration) = object
        .get("integration")
        .and_then(|value| serde_json::from_value::<IntegrationSettings>(value.clone()).ok())
    {
        settings.integration = integration;
    }
    if let Some(updates) = object
        .get("updates")
        .and_then(|value| serde_json::from_value::<UpdateSettings>(value.clone()).ok())
    {
        settings.updates = updates;
    }
    if let Some(diagnostics) = object
        .get("diagnostics")
        .and_then(|value| serde_json::from_value::<DiagnosticsSettings>(value.clone()).ok())
    {
        settings.diagnostics = diagnostics;
    }
    if let Some(intelligence) = object
        .get("intelligence")
        .and_then(|value| serde_json::from_value::<IntelligenceSettings>(value.clone()).ok())
    {
        settings.intelligence = intelligence;
    }
    if let Some(roots) = object
        .get("portable_roots")
        .and_then(|value| serde_json::from_value::<Vec<String>>(value.clone()).ok())
    {
        settings.portable_roots = roots;
    }
    settings.normalized()
}

fn width_value(value: Option<&Value>, fallback: u16) -> u16 {
    value
        .and_then(Value::as_u64)
        .map(|value| value.min(u64::from(u16::MAX)) as u16)
        .unwrap_or(fallback)
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn path_prefers_sandbox_then_roaming_app_data() {
        assert_eq!(
            settings_path_with(
                Some(OsStr::new(r"C:\Sandbox")),
                Some(OsStr::new(r"C:\Users\Fake\AppData\Roaming")),
            ),
            Some(PathBuf::from(r"C:\Sandbox\settings.json"))
        );
        assert_eq!(
            settings_path_with(None, Some(OsStr::new(r"C:\Users\Fake\AppData\Roaming"))),
            Some(PathBuf::from(
                r"C:\Users\Fake\AppData\Roaming\unis\settings.json"
            ))
        );
        assert_eq!(settings_path_with(None, None), None);
    }

    #[test]
    fn missing_settings_load_defaults_and_reset_is_idempotent() {
        let dir = tempdir().expect("temp dir");
        let store = FileSettingsStore::new(dir.path().join("unis").join("settings.json"));
        assert_eq!(store.load().expect("load defaults"), UiSettings::default());
        store.reset().expect("reset missing file");
        store.reset().expect("reset is idempotent");
    }

    #[test]
    fn saves_clamped_settings_atomically_and_round_trips() {
        let dir = tempdir().expect("temp dir");
        let settings_dir = dir.path().join("unis");
        let store = FileSettingsStore::new(settings_dir.join("settings.json"));
        let settings = UiSettings {
            language: Some(AppLanguage::En),
            theme: ThemePreference::Dark,
            include_system_and_updates: true,
            column_widths: ColumnWidths::from_array([9_999, 1, 120, 110, 140]),
            ..UiSettings::default()
        };
        store.save(&settings).expect("save");

        let saved = store.load().expect("load");
        assert_eq!(saved.language, Some(AppLanguage::En));
        assert_eq!(saved.theme, ThemePreference::Dark);
        assert!(saved.include_system_and_updates);
        assert_eq!(saved.column_widths.to_array(), [600, 100, 120, 110, 140]);
        let entries: Vec<_> = fs::read_dir(&settings_dir)
            .expect("settings dir")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0], OsStr::new("settings.json"));

        let updated = UiSettings {
            theme: ThemePreference::Light,
            ..saved
        };
        store.save(&updated).expect("overwrite");
        assert_eq!(store.load().expect("reload").theme, ThemePreference::Light);
    }

    #[test]
    fn invalid_fields_fall_back_independently() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            br#"{
                "language": "fr",
                "theme": "dark",
                "include_system_and_updates": true,
                "base_palette": {"custom": "not-a-color"},
                "accent": {"preset": "ultraviolet"},
                "material": "fake-mica",
                "motion": "warp-speed",
                "unknown": {"future": true},
                "column_widths": {
                    "name": 9999,
                    "publisher": "wide",
                    "version": -4,
                    "size": 0,
                    "install_date": 250
                }
            }"#,
        )
        .expect("fixture");
        let store = FileSettingsStore::new(path);
        let loaded = store.load().expect("load");
        assert_eq!(loaded.language, None);
        assert_eq!(loaded.theme, ThemePreference::Dark);
        assert!(loaded.include_system_and_updates);
        assert_eq!(loaded.column_widths.to_array(), [600, 180, 100, 72, 250]);
        assert_eq!(loaded.base_palette, BasePalettePreference::Neutral);
        assert_eq!(loaded.accent, AccentPreference::System);
        assert_eq!(loaded.material, WindowMaterialPreference::System);
        assert_eq!(loaded.motion, MotionPreference::System);
    }

    #[test]
    fn appearance_fields_persist_independently_and_upgrade_old_files() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("settings.json");
        let store = FileSettingsStore::new(&path);
        let settings = UiSettings {
            language: Some(AppLanguage::En),
            theme: ThemePreference::Dark,
            base_palette: BasePalettePreference::Sage,
            surface_pattern: SurfacePattern::Gradient,
            accent: AccentPreference::Custom(unis_core::ColorHex::from_rgb(0x12, 0x34, 0x56)),
            material: WindowMaterialPreference::Mica,
            motion: MotionPreference::Reduced,
            include_system_and_updates: true,
            column_widths: ColumnWidths::from_array([321, 200, 120, 100, 130]),
            ..UiSettings::default()
        };
        store.save(&settings).expect("save appearance");
        assert_eq!(store.load().expect("reload appearance"), settings);

        fs::write(
            &path,
            br#"{
                "language": "en",
                "theme": "dark",
                "include_system_and_updates": true,
                "column_widths": {"name": 432}
            }"#,
        )
        .expect("old fixture");
        let old = store.load().expect("old settings remain readable");
        assert_eq!(old.language, Some(AppLanguage::En));
        assert_eq!(old.theme, ThemePreference::Dark);
        assert!(old.include_system_and_updates);
        assert_eq!(old.column_widths.name, 432);
        assert_eq!(old.base_palette, BasePalettePreference::Neutral);
        assert_eq!(old.accent, AccentPreference::System);
        assert_eq!(old.material, WindowMaterialPreference::System);
        assert_eq!(old.motion, MotionPreference::System);
        assert_eq!(old.surface_pattern, SurfacePattern::Solid);
    }

    #[test]
    fn legacy_proxy_route_migrates_to_the_proxy_field() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("settings.json");
        let store = FileSettingsStore::new(&path);
        fs::write(
            &path,
            br#"{
                "updates": {
                    "auto_check": true,
                    "channel": "stable",
                    "mirror_or_proxy": "proxy:http://127.0.0.1:7890"
                }
            }"#,
        )
        .expect("legacy proxy fixture");
        let loaded = store.load().expect("legacy proxy settings load");
        assert_eq!(loaded.updates.mirror_or_proxy, None);
        assert_eq!(
            loaded.updates.proxy.as_deref(),
            Some("http://127.0.0.1:7890")
        );

        fs::write(
            &path,
            br#"{
                "updates": {
                    "mirror_or_proxy": "https://ghfast.top/",
                    "proxy": "http://127.0.0.1:7890"
                }
            }"#,
        )
        .expect("combined route and proxy fixture");
        let combined = store.load().expect("combined settings load");
        assert_eq!(
            combined.updates.mirror_or_proxy.as_deref(),
            Some("https://ghfast.top/")
        );
        assert_eq!(
            combined.updates.proxy.as_deref(),
            Some("http://127.0.0.1:7890")
        );
    }

    #[test]
    fn corrupt_or_oversized_settings_fall_back_to_defaults() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("settings.json");
        let store = FileSettingsStore::new(&path);
        fs::write(&path, b"{not json").expect("fixture");
        assert_eq!(store.load().expect("corrupt"), UiSettings::default());
        fs::write(&path, b"[]").expect("fixture");
        assert_eq!(store.load().expect("wrong root"), UiSettings::default());
        fs::write(&path, vec![b' '; MAX_SETTINGS_BYTES as usize + 1]).expect("fixture");
        assert_eq!(store.load().expect("oversized"), UiSettings::default());
    }

    #[test]
    fn reset_removes_the_settings_file() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("settings.json");
        let store = FileSettingsStore::new(&path);
        store
            .save(&UiSettings {
                theme: ThemePreference::Dark,
                ..UiSettings::default()
            })
            .expect("save");
        assert!(path.is_file());
        store.reset().expect("reset");
        assert!(!path.exists());
        assert_eq!(
            store.load().expect("load after reset"),
            UiSettings::default()
        );
    }

    #[test]
    fn loads_and_migrates_v1_settings_schema_cleanly() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("settings.json");
        fs::write(&path, br#"{"version":1,"language":"en","theme":"dark"}"#).expect("fixture");
        let store = FileSettingsStore::new(&path);
        let loaded = store.load().expect("migrated load");
        assert_eq!(loaded.schema_version, unis_core::SETTINGS_SCHEMA_VERSION);
        assert_eq!(loaded.language, Some(AppLanguage::En));
        assert_eq!(loaded.theme, ThemePreference::Dark);
        assert!(loaded.default_backup_before_cleanup);
        assert!(loaded.single_instance);
    }
}
