//! Bounded, read-only discovery for common Windows user ecosystems:
//! Scoop, WinGet portable packages, Steam libraries, and Epic Games manifests.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use unis_core::SystemLocations;

const MAX_ITEMS_PER_ECOSYSTEM: usize = 512;

/// Third-party package manager or game library ecosystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EcosystemKind {
    Scoop,
    WingetPortable,
    Steam,
    Epic,
}

/// One read-only discovered application inside an external user ecosystem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcosystemApp {
    pub ecosystem: EcosystemKind,
    pub id: String,
    pub name: String,
    pub install_location: PathBuf,
    pub estimated_size_bytes: Option<u64>,
}

/// Discover Scoop apps under `<userprofile>\scoop\apps`.
pub fn discover_scoop_apps(scoop_apps_dir: &Path) -> Vec<EcosystemApp> {
    let Ok(entries) = fs::read_dir(scoop_apps_dir) else {
        return Vec::new();
    };
    let mut apps = Vec::new();
    for entry in entries.flatten().take(MAX_ITEMS_PER_ECOSYSTEM) {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.eq_ignore_ascii_case("scoop") {
            continue;
        }
        apps.push(EcosystemApp {
            ecosystem: EcosystemKind::Scoop,
            id: format!("scoop:{name}"),
            name,
            install_location: path,
            estimated_size_bytes: None,
        });
    }
    apps
}

/// Discover WinGet portable packages under `%LOCALAPPDATA%\Microsoft\WinGet\Packages`.
pub fn discover_winget_portable_apps(packages_dir: &Path) -> Vec<EcosystemApp> {
    let Ok(entries) = fs::read_dir(packages_dir) else {
        return Vec::new();
    };
    let mut apps = Vec::new();
    for entry in entries.flatten().take(MAX_ITEMS_PER_ECOSYSTEM) {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let folder = entry.file_name().to_string_lossy().into_owned();
        let display = folder.split('_').next().unwrap_or(&folder).to_string();
        apps.push(EcosystemApp {
            ecosystem: EcosystemKind::WingetPortable,
            id: format!("winget-portable:{folder}"),
            name: display,
            install_location: path,
            estimated_size_bytes: None,
        });
    }
    apps
}

/// Discover Steam games from `steamapps\appmanifest_*.acf` manifests (read-only).
pub fn discover_steam_apps(steamapps_dir: &Path) -> Vec<EcosystemApp> {
    let Ok(entries) = fs::read_dir(steamapps_dir) else {
        return Vec::new();
    };
    let mut apps = Vec::new();
    for entry in entries.flatten().take(MAX_ITEMS_PER_ECOSYSTEM) {
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !file_name.starts_with("appmanifest_") || !file_name.ends_with(".acf") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        if let Some(parsed) = parse_steam_acf(&raw, steamapps_dir) {
            apps.push(parsed);
        }
    }
    apps
}

fn parse_steam_acf(raw: &str, steamapps_dir: &Path) -> Option<EcosystemApp> {
    let mut app_id = None;
    let mut name = None;
    let mut install_dir = None;
    let mut size_on_disk = None;

    for line in raw.lines() {
        let mut parts = line.split('"').skip(1);
        let Some(key) = parts.next() else {
            continue;
        };
        let _gap = parts.next();
        let Some(val) = parts.next() else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "appid" => app_id = Some(val.to_string()),
            "name" => name = Some(val.to_string()),
            "installdir" => install_dir = Some(val.to_string()),
            "sizeondisk" => size_on_disk = val.parse::<u64>().ok(),
            _ => {}
        }
    }

    let id = app_id?;
    let name = name?;
    let folder = install_dir?;
    Some(EcosystemApp {
        ecosystem: EcosystemKind::Steam,
        id: format!("steam:{id}"),
        name,
        install_location: steamapps_dir.join("common").join(folder),
        estimated_size_bytes: size_on_disk,
    })
}

/// Discover Epic Games manifests (`*.item` JSON files) read-only.
pub fn discover_epic_apps(manifests_dir: &Path) -> Vec<EcosystemApp> {
    let Ok(entries) = fs::read_dir(manifests_dir) else {
        return Vec::new();
    };
    let mut apps = Vec::new();
    for entry in entries.flatten().take(MAX_ITEMS_PER_ECOSYSTEM) {
        let path = entry.path();
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("item"))
        {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let Some(name) = val.get("DisplayName").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(loc) = val.get("InstallLocation").and_then(|v| v.as_str()) else {
            continue;
        };
        let app_name = val.get("AppName").and_then(|v| v.as_str()).unwrap_or(name);
        let size = val.get("InstallSize").and_then(|v| v.as_u64());
        apps.push(EcosystemApp {
            ecosystem: EcosystemKind::Epic,
            id: format!("epic:{app_name}"),
            name: name.to_string(),
            install_location: PathBuf::from(loc),
            estimated_size_bytes: size,
        });
    }
    apps
}

/// Run bounded read-only discovery across default user ecosystem locations.
pub fn discover_all_ecosystem_apps(locations: &SystemLocations) -> Vec<EcosystemApp> {
    let mut out = Vec::new();
    if let Some(profile) = locations.user_profile.as_deref() {
        out.extend(discover_scoop_apps(&profile.join("scoop").join("apps")));
    }
    if let Some(local) = locations.local_app_data.as_deref() {
        out.extend(discover_winget_portable_apps(
            &local.join("Microsoft").join("WinGet").join("Packages"),
        ));
    }
    if let Some(pf86) = locations.program_files_x86.as_deref() {
        out.extend(discover_steam_apps(&pf86.join("Steam").join("steamapps")));
    }
    if let Some(pd) = locations.program_data.as_deref() {
        out.extend(discover_epic_apps(
            &pd.join("Epic")
                .join("EpicGamesLauncher")
                .join("Data")
                .join("Manifests"),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scoop_winget_steam_and_epic_ecosystems() {
        let temp = tempfile::tempdir().expect("tempdir");

        // Scoop
        let scoop = temp.path().join("scoop");
        fs::create_dir_all(scoop.join("ripgrep")).expect("mkdir");
        fs::create_dir_all(scoop.join("scoop")).expect("mkdir");
        let scoop_apps = discover_scoop_apps(&scoop);
        assert_eq!(scoop_apps.len(), 1);
        assert_eq!(scoop_apps[0].name, "ripgrep");

        // WinGet portable
        let winget = temp.path().join("winget");
        fs::create_dir_all(winget.join("Contoso.Tool_Microsoft.Winget.Source_8wekyb3d8bbwe"))
            .expect("mkdir");
        let wg_apps = discover_winget_portable_apps(&winget);
        assert_eq!(wg_apps.len(), 1);
        assert_eq!(wg_apps[0].name, "Contoso.Tool");

        // Steam
        let steam = temp.path().join("steamapps");
        fs::create_dir_all(&steam).expect("mkdir");
        fs::write(
            steam.join("appmanifest_4242.acf"),
            "\"AppState\"\n{\n\t\"appid\"\t\t\"4242\"\n\t\"name\"\t\t\"Contoso Quest\"\n\t\"installdir\"\t\t\"ContosoQuest\"\n\t\"SizeOnDisk\"\t\t\"2048000\"\n}\n",
        )
        .expect("write");
        let steam_apps = discover_steam_apps(&steam);
        assert_eq!(steam_apps.len(), 1);
        assert_eq!(steam_apps[0].name, "Contoso Quest");
        assert_eq!(steam_apps[0].estimated_size_bytes, Some(2_048_000));

        // Epic
        let epic = temp.path().join("epic");
        fs::create_dir_all(&epic).expect("mkdir");
        fs::write(
            epic.join("contoso.item"),
            r#"{"DisplayName":"Contoso Arena","AppName":"ContosoArena","InstallLocation":"D:\\Games\\ContosoArena","InstallSize":5000000}"#,
        )
        .expect("write");
        let epic_apps = discover_epic_apps(&epic);
        assert_eq!(epic_apps.len(), 1);
        assert_eq!(epic_apps[0].name, "Contoso Arena");
        assert_eq!(epic_apps[0].estimated_size_bytes, Some(5_000_000));
    }
}
