//! Pure CSV and JSON inventory exporters.

use crate::{AppSource, InstallScope, InstalledApp};

/// Supported inventory export file formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    Json,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }
}

/// Render installed applications as UTF-8 CSV (RFC 4180 escaped, with UTF-8 BOM for Excel).
pub fn export_apps_csv(apps: &[InstalledApp]) -> String {
    let mut out = String::from(
        "\u{FEFF}id,name,publisher,version,size_kb,install_date,scope,source,install_location,uninstall_command,quiet_uninstall_command\r\n",
    );
    for app in apps {
        let size_kb = app
            .estimated_size_kb
            .map(|kb| kb.to_string())
            .unwrap_or_default();
        let scope = match app.install_scope {
            InstallScope::Machine => "machine",
            InstallScope::CurrentUser => "current-user",
        };
        let source = match &app.source {
            AppSource::Msi { .. } => "msi",
            AppSource::Registry { .. } => "registry",
            AppSource::Appx { .. } => "appx",
        };
        let location = app
            .install_location
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let fields = [
            app.id.as_str(),
            app.name.as_str(),
            app.publisher.as_deref().unwrap_or(""),
            app.version.as_deref().unwrap_or(""),
            size_kb.as_str(),
            app.install_date.as_deref().unwrap_or(""),
            scope,
            source,
            location.as_str(),
            app.uninstall_string.as_deref().unwrap_or(""),
            app.quiet_uninstall_string.as_deref().unwrap_or(""),
        ];
        for (idx, field) in fields.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str(&csv_escape(field));
        }
        out.push_str("\r\n");
    }
    out
}

/// Render installed applications as pretty-printed JSON.
pub fn export_apps_json(apps: &[InstalledApp]) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(apps)
}

fn csv_escape(value: &str) -> String {
    let needs_quotes = value.contains([',', '"', '\r', '\n']);
    // Prevent spreadsheet formula injection on untrusted display names / paths.
    let neutralized = if matches!(value.as_bytes().first(), Some(b'=' | b'+' | b'-' | b'@')) {
        format!("'{value}")
    } else {
        value.to_string()
    };
    if needs_quotes || neutralized.contains('"') {
        format!("\"{}\"", neutralized.replace('"', "\"\""))
    } else {
        neutralized
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{RegistryHive, RegistryView};

    fn sample_app(name: &str) -> InstalledApp {
        InstalledApp {
            id: "registry:hklm:64:Contoso".to_string(),
            name: name.to_string(),
            publisher: Some("Contoso, \"Inc.\"".to_string()),
            version: Some("1.2.3".to_string()),
            install_date: Some("20260401".to_string()),
            estimated_size_kb: Some(4096),
            install_location: Some(PathBuf::from(r"C:\Program Files\Contoso")),
            display_icon: None,
            uninstall_string: Some(r#""C:\Program Files\Contoso\unins000.exe""#.to_string()),
            quiet_uninstall_string: None,
            install_scope: InstallScope::Machine,
            system_component: false,
            is_update: false,
            source: AppSource::Registry {
                hive: RegistryHive::LocalMachine,
                view: RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
        }
    }

    #[test]
    fn csv_escapes_quotes_commas_and_formula_prefixes() {
        let csv = export_apps_csv(&[sample_app("=Contoso, App")]);
        assert!(csv.starts_with('\u{FEFF}'));
        assert!(csv.contains("\"'=Contoso, App\""));
        assert!(csv.contains("\"Contoso, \"\"Inc.\"\"\""));
    }

    #[test]
    fn json_export_round_trips_installed_apps() {
        let apps = vec![sample_app("Contoso Studio")];
        let json = export_apps_json(&apps).expect("serialize");
        let parsed: Vec<InstalledApp> = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed, apps);
    }
}
