//! Explicit, idempotent versioned schema migrations for `settings.json`, `history.json`,
//! and backup `manifest.json`.

use serde_json::{Map, Value};

use crate::{BACKUP_MANIFEST_VERSION, HISTORY_VERSION, SETTINGS_SCHEMA_VERSION};

/// Summary returned when migrating a persisted JSON document to the current schema version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationOutcome {
    pub from_version: u32,
    pub to_version: u32,
    pub migrated: bool,
    pub value: Value,
}

/// Migrate a `settings.json` JSON value up to [`SETTINGS_SCHEMA_VERSION`].
/// Idempotent: running on an already-current document returns `migrated = false`.
pub fn migrate_settings_json(mut value: Value) -> MigrationOutcome {
    let from_version = value
        .get("schema_version")
        .or_else(|| value.get("version"))
        .and_then(Value::as_u64)
        .map(|v| v as u32)
        .unwrap_or(1);

    let mut current = from_version;
    let mut migrated = false;

    if let Some(obj) = value.as_object_mut() {
        // v1 -> v2: introduce structured M7–M12 preference blocks with safe defaults.
        if current < 2 {
            obj.entry("startup_page".to_string())
                .or_insert_with(|| Value::String("software".to_string()));
            obj.entry("remember_window_placement".to_string())
                .or_insert(Value::Bool(true));
            obj.entry("single_instance".to_string())
                .or_insert(Value::Bool(true));
            obj.entry("details_pane_visible".to_string())
                .or_insert(Value::Bool(true));
            obj.entry("confirm_delete_shortcut".to_string())
                .or_insert(Value::Bool(true));
            obj.entry("auto_scan_after_uninstall".to_string())
                .or_insert(Value::Bool(true));
            obj.entry("default_backup_before_cleanup".to_string())
                .or_insert(Value::Bool(true));
            obj.entry("high_risk".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            obj.entry("integration".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            obj.entry("updates".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            obj.entry("diagnostics".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            obj.entry("intelligence".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            current = 2;
            migrated = true;
        }
        if current < SETTINGS_SCHEMA_VERSION {
            current = SETTINGS_SCHEMA_VERSION;
            migrated = true;
        }
        if migrated || obj.get("schema_version").and_then(Value::as_u64) != Some(u64::from(current))
        {
            obj.insert("schema_version".to_string(), Value::from(current));
        }
    }

    MigrationOutcome {
        from_version,
        to_version: current,
        migrated,
        value,
    }
}

/// Migrate a `history.json` JSON value up to [`HISTORY_VERSION`].
pub fn migrate_history_json(mut value: Value) -> MigrationOutcome {
    let from_version = value
        .get("version")
        .and_then(Value::as_u64)
        .map(|v| v as u32)
        .unwrap_or(0);
    let mut current = from_version;
    let mut migrated = false;

    if let Some(obj) = value.as_object_mut() {
        if current < HISTORY_VERSION {
            obj.entry("entries".to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
            current = HISTORY_VERSION;
            obj.insert("version".to_string(), Value::from(current));
            migrated = true;
        }
    } else if value.is_array() {
        // Legacy raw array of entries wrapped into versioned envelope.
        let mut envelope = Map::new();
        envelope.insert("version".to_string(), Value::from(HISTORY_VERSION));
        envelope.insert("entries".to_string(), value);
        value = Value::Object(envelope);
        current = HISTORY_VERSION;
        migrated = true;
    }

    MigrationOutcome {
        from_version,
        to_version: current,
        migrated,
        value,
    }
}

/// Migrate a quarantine backup `manifest.json` value up to [`BACKUP_MANIFEST_VERSION`].
pub fn migrate_backup_manifest_json(mut value: Value) -> MigrationOutcome {
    let from_version = value
        .get("version")
        .and_then(Value::as_u64)
        .map(|v| v as u32)
        .unwrap_or(0);
    let mut current = from_version;
    let mut migrated = false;

    if let Some(obj) = value.as_object_mut()
        && current < BACKUP_MANIFEST_VERSION
    {
        obj.entry("entries".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        current = BACKUP_MANIFEST_VERSION;
        obj.insert("version".to_string(), Value::from(current));
        migrated = true;
    }

    MigrationOutcome {
        from_version,
        to_version: current,
        migrated,
        value,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::UiSettings;

    #[test]
    fn settings_v1_migrates_cleanly_to_v2_and_is_idempotent() {
        let v1 = json!({
            "version": 1,
            "language": "en",
            "theme": "dark"
        });
        let first = migrate_settings_json(v1);
        assert!(first.migrated);
        assert_eq!(first.from_version, 1);
        assert_eq!(first.to_version, SETTINGS_SCHEMA_VERSION);
        let parsed: UiSettings =
            serde_json::from_value(first.value.clone()).expect("deserializes as UiSettings");
        assert_eq!(parsed.language, Some(crate::AppLanguage::En));
        assert!(parsed.default_backup_before_cleanup);

        let second = migrate_settings_json(first.value);
        assert!(!second.migrated);
    }

    #[test]
    fn history_legacy_array_and_manifest_upgrade_cleanly() {
        let legacy = json!([]);
        let migrated = migrate_history_json(legacy);
        assert!(migrated.migrated);
        assert_eq!(migrated.to_version, HISTORY_VERSION);
        assert_eq!(migrated.value["version"], HISTORY_VERSION);

        let manifest = migrate_backup_manifest_json(json!({ "id": "1700000000-contoso" }));
        assert!(manifest.migrated);
        assert_eq!(manifest.to_version, BACKUP_MANIFEST_VERSION);
    }
}
