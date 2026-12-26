//! Read-only ownership lookup: match an observed file, folder, or window to
//! installed applications by registered install location and by name.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::InstalledApp;
use crate::leftover::OwnershipEvidence;
use crate::windows_path::NormalizedPath;

/// A visible top-level window offered for ownership lookup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerWindow {
    pub title: String,
    pub process_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<PathBuf>,
}

/// What the user pointed unis at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OwnerObservation {
    Path {
        path: PathBuf,
        directory: bool,
    },
    Window {
        title: String,
        process_id: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        executable: Option<PathBuf>,
    },
}

impl OwnerObservation {
    pub fn path(path: impl Into<PathBuf>, directory: bool) -> Self {
        Self::Path {
            path: path.into(),
            directory,
        }
    }

    pub fn from_window(window: &OwnerWindow) -> Self {
        Self::Window {
            title: window.title.clone(),
            process_id: window.process_id,
            executable: window.executable.clone(),
        }
    }
}

/// One installed app that may own the observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerMatch {
    pub app_id: String,
    pub app_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    pub evidence: OwnershipEvidence,
    /// The observed fact that matched: the registered install location, a
    /// path component, or the window title.
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_location: Option<PathBuf>,
}

/// Result of a read-only ownership lookup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnershipLookup {
    pub observation: OwnerObservation,
    /// Ranked installed apps: registered-location evidence first, then name
    /// matches ordered by app name.
    pub matches: Vec<OwnerMatch>,
    /// A name derived from the observation that can be scanned for orphaned
    /// leftovers when no installed app owns the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orphan_name: Option<String>,
}

impl OwnershipLookup {
    /// The most likely installed app, if any.
    pub fn best(&self) -> Option<&OwnerMatch> {
        self.matches.first()
    }

    /// The strongest match backed by registered location evidence.
    pub fn confident(&self) -> Option<&OwnerMatch> {
        self.matches.iter().find(|found| found.evidence.is_strong())
    }
}

/// Rank installed apps by how strongly the observation points at them.
pub fn lookup_ownership(
    installed: &[InstalledApp],
    observation: &OwnerObservation,
) -> OwnershipLookup {
    let observed_path =
        observation_path(observation).and_then(|path| NormalizedPath::parse(path).ok());
    let mut matches = Vec::new();
    for app in installed {
        if let Some(location) = app
            .install_location
            .as_deref()
            .and_then(normalize_install_location)
            && let Some(observed) = &observed_path
            && location.is_same_or_ancestor_of(observed)
        {
            matches.push(owner_match(
                app,
                OwnershipEvidence::RegisteredInstallLocation,
                app.install_location
                    .as_deref()
                    .map(|path| path.to_string_lossy().to_string())
                    .unwrap_or_default(),
            ));
            continue;
        }
        if let Some(detail) = name_match_detail(app, observation) {
            matches.push(owner_match(app, OwnershipEvidence::NameMatch, detail));
        }
    }
    matches.sort_by(|left, right| {
        evidence_rank(left.evidence)
            .cmp(&evidence_rank(right.evidence))
            .then_with(|| {
                left.app_name
                    .to_lowercase()
                    .cmp(&right.app_name.to_lowercase())
            })
            .then_with(|| left.app_id.cmp(&right.app_id))
    });
    OwnershipLookup {
        observation: observation.clone(),
        matches,
        orphan_name: orphan_name(observation),
    }
}

fn owner_match(app: &InstalledApp, evidence: OwnershipEvidence, detail: String) -> OwnerMatch {
    OwnerMatch {
        app_id: app.id.clone(),
        app_name: app.name.clone(),
        version: app.version.clone(),
        publisher: app.publisher.clone(),
        evidence,
        detail,
        install_location: app.install_location.clone(),
    }
}

fn evidence_rank(evidence: OwnershipEvidence) -> u8 {
    match evidence {
        OwnershipEvidence::RegisteredInstallLocation => 0,
        OwnershipEvidence::NameMatch => 1,
        _ => 2,
    }
}

fn observation_path(observation: &OwnerObservation) -> Option<&Path> {
    match observation {
        OwnerObservation::Path { path, .. } => Some(path),
        OwnerObservation::Window { executable, .. } => executable.as_deref(),
    }
}

fn normalize_install_location(location: &Path) -> Option<NormalizedPath> {
    let text = location.to_string_lossy();
    let trimmed = text.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    let normalized = NormalizedPath::parse(Path::new(trimmed)).ok()?;
    (!normalized.is_filesystem_root()).then_some(normalized)
}

fn name_match_detail(app: &InstalledApp, observation: &OwnerObservation) -> Option<String> {
    let app_name = app.name.trim();
    if app_name.is_empty() {
        return None;
    }
    match observation {
        OwnerObservation::Path { path, .. } => {
            matching_component(path, app_name).map(str::to_string)
        }
        OwnerObservation::Window {
            title, executable, ..
        } => {
            if contains_app_name(title, app_name) {
                return Some(title.clone());
            }
            executable
                .as_deref()
                .and_then(|path| matching_component(path, app_name))
                .map(str::to_string)
        }
    }
}

fn matching_component<'a>(path: &'a Path, app_name: &str) -> Option<&'a str> {
    path.components().rev().find_map(|component| {
        let std::path::Component::Normal(name) = component else {
            return None;
        };
        let text = name.to_str()?;
        contains_app_name(text, app_name).then_some(text)
    })
}

fn contains_app_name(haystack: &str, app_name: &str) -> bool {
    let haystack = haystack.to_lowercase();
    let name = app_name.trim().to_lowercase();
    if name.chars().count() < 2 {
        return false;
    }
    let mut search_from = 0;
    while let Some(offset) = haystack[search_from..].find(&name) {
        let start = search_from + offset;
        let end = start + name.len();
        let before = haystack[..start].chars().next_back();
        let after = haystack[end..].chars().next();
        if before.is_none_or(|character| !character.is_alphanumeric())
            && after.is_none_or(|character| !character.is_alphanumeric())
        {
            return true;
        }
        search_from = start + haystack[start..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

fn orphan_name(observation: &OwnerObservation) -> Option<String> {
    match observation {
        OwnerObservation::Path { path, directory } => path_orphan_name(path, *directory),
        OwnerObservation::Window {
            title, executable, ..
        } => executable
            .as_deref()
            .and_then(Path::file_stem)
            .map(clean_name)
            .filter(|name| !name.is_empty())
            .or_else(|| {
                title
                    .split(" - ")
                    .next()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_string)
            }),
    }
}

fn path_orphan_name(path: &Path, directory: bool) -> Option<String> {
    let components: Vec<&std::ffi::OsStr> = path
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    if is_user_profile_root(&components) {
        return None;
    }
    let container_index = components
        .iter()
        .rposition(|name| is_container_folder(&name.to_string_lossy()));
    let (source, is_last) = match container_index {
        Some(index) => (
            components.get(index + 1).copied()?,
            index + 1 == components.len() - 1,
        ),
        None => (*components.last()?, true),
    };
    let text = if is_last && !directory {
        Path::new(source).file_stem().map(clean_name)?
    } else {
        clean_name(source)
    };
    (!text.is_empty() && !is_container_folder(&text)).then_some(text)
}

fn clean_name(name: &std::ffi::OsStr) -> String {
    name.to_string_lossy().trim().to_string()
}

fn is_user_profile_root(components: &[&std::ffi::OsStr]) -> bool {
    components.len() == 2 && components[0].eq_ignore_ascii_case("users")
}

fn is_container_folder(name: &str) -> bool {
    matches!(
        name.to_lowercase().as_str(),
        "program files"
            | "program files (x86)"
            | "programdata"
            | "windows"
            | "system32"
            | "appdata"
            | "local"
            | "locallow"
            | "roaming"
            | "programs"
            | "common files"
            | "desktop"
            | "downloads"
            | "documents"
            | "temp"
            | "start menu"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppSource, InstallScope, RegistryHive, RegistryView};

    fn installed(id: &str, name: &str, location: Option<&str>) -> InstalledApp {
        InstalledApp {
            id: id.to_string(),
            name: name.to_string(),
            version: Some("1.0".to_string()),
            publisher: Some("Contoso".to_string()),
            install_location: location.map(PathBuf::from),
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: RegistryView::Registry64,
                key: id.to_string(),
            },
            install_scope: InstallScope::CurrentUser,
            system_component: false,
            is_update: false,
        }
    }

    fn apps() -> Vec<InstalledApp> {
        vec![
            installed(
                "registry:hklm:64:Contoso",
                "Contoso Editor",
                Some(r"C:\Program Files\Contoso"),
            ),
            installed(
                "registry:hklm:64:Fabrikam",
                "Fabrikam Viewer",
                Some(r"C:\Program Files\Fabrikam"),
            ),
        ]
    }

    #[test]
    fn matches_a_file_or_folder_under_a_registered_install_location() {
        let file = OwnerObservation::path(r"C:\Program Files\Contoso\bin\Editor.EXE", false);
        let lookup = lookup_ownership(&apps(), &file);
        let best = lookup.best().expect("match");
        assert_eq!(best.app_id, "registry:hklm:64:Contoso");
        assert_eq!(best.evidence, OwnershipEvidence::RegisteredInstallLocation);
        assert_eq!(best.detail, r"C:\Program Files\Contoso");
        assert_eq!(lookup.matches.len(), 1);
        assert_eq!(lookup.orphan_name.as_deref(), Some("Contoso"));
        assert!(lookup.confident().is_some());

        let folder = OwnerObservation::path(r"C:\Program Files\Contoso", true);
        let lookup = lookup_ownership(&apps(), &folder);
        assert_eq!(
            lookup.best().expect("match").app_id,
            "registry:hklm:64:Contoso"
        );

        let cased = OwnerObservation::path(r"c:\program files\CONTOSO", true);
        assert_eq!(
            lookup_ownership(&apps(), &cased)
                .best()
                .expect("match")
                .app_id,
            "registry:hklm:64:Contoso"
        );
    }

    #[test]
    fn does_not_treat_a_drive_root_install_location_as_an_owner() {
        let apps = vec![installed("root", "Root App", Some(r"C:\"))];
        let lookup = lookup_ownership(
            &apps,
            &OwnerObservation::path(r"C:\Program Files\Other\app.exe", false),
        );
        assert!(lookup.matches.is_empty());
    }

    #[test]
    fn falls_back_to_name_evidence_from_folders_windows_and_executables() {
        let folder = OwnerObservation::path(r"D:\Apps\Contoso Editor", true);
        let lookup = lookup_ownership(&apps(), &folder);
        assert_eq!(
            lookup.best().expect("match").app_id,
            "registry:hklm:64:Contoso"
        );
        assert_eq!(
            lookup.best().expect("match").evidence,
            OwnershipEvidence::NameMatch
        );
        assert_eq!(lookup.best().expect("match").detail, "Contoso Editor");
        assert!(lookup.confident().is_none());

        let window = OwnerWindow {
            title: "Contoso Editor - Untitled".to_string(),
            process_id: 42,
            executable: Some(PathBuf::from(r"D:\Tools\editor.exe")),
        };
        let lookup = lookup_ownership(&apps(), &OwnerObservation::from_window(&window));
        assert_eq!(
            lookup.best().expect("match").evidence,
            OwnershipEvidence::NameMatch
        );
        assert_eq!(
            lookup.best().expect("match").detail,
            "Contoso Editor - Untitled"
        );

        let executable = OwnerWindow {
            title: "Untitled".to_string(),
            process_id: 42,
            executable: Some(PathBuf::from(r"D:\Tools\Contoso Editor\editor.exe")),
        };
        let lookup = lookup_ownership(&apps(), &OwnerObservation::from_window(&executable));
        assert_eq!(lookup.best().expect("match").detail, "Contoso Editor");
    }

    #[test]
    fn ranks_registered_location_above_name_matches() {
        let apps = vec![
            installed("name", "Contoso Tools", Some(r"D:\Zeta")),
            installed(
                "strong",
                "Contoso Editor",
                Some(r"C:\Program Files\Contoso"),
            ),
        ];
        let observation =
            OwnerObservation::path(r"C:\Program Files\Contoso\Contoso Tools.exe", false);
        let lookup = lookup_ownership(&apps, &observation);
        assert_eq!(lookup.matches.len(), 2);
        assert_eq!(lookup.matches[0].app_id, "strong");
        assert_eq!(lookup.matches[1].app_id, "name");
        assert_eq!(lookup.matches[1].evidence, OwnershipEvidence::NameMatch);
    }

    #[test]
    fn name_matches_respect_word_boundaries_and_ignore_tiny_names() {
        assert!(contains_app_name("Contoso Editor.exe", "Contoso Editor"));
        assert!(contains_app_name("7-Zip File Manager", "7-Zip"));
        assert!(!contains_app_name("Contosoo Editor", "Contoso"));
        assert!(!contains_app_name("Contoso", "Co"));
        assert!(!contains_app_name("", "Contoso"));
        assert!(contains_app_name(
            "Editor — Contoso Editor",
            "Contoso Editor"
        ));
    }

    #[test]
    fn derives_orphan_candidates_and_skips_generic_container_folders() {
        let file = OwnerObservation::path(r"C:\Program Files\Acme\acme.exe", false);
        assert_eq!(
            lookup_ownership(&[], &file).orphan_name.as_deref(),
            Some("Acme")
        );

        let container_file = OwnerObservation::path(r"C:\Program Files\acme.exe", false);
        assert_eq!(
            lookup_ownership(&[], &container_file)
                .orphan_name
                .as_deref(),
            Some("acme")
        );

        let container = OwnerObservation::path(r"C:\Program Files", true);
        assert_eq!(lookup_ownership(&[], &container).orphan_name, None);

        let tool_in_profile =
            OwnerObservation::path(r"C:\Users\Contoso\tools\widget\widget.exe", false);
        assert_eq!(
            lookup_ownership(&[], &tool_in_profile)
                .orphan_name
                .as_deref(),
            Some("widget")
        );

        let profile_root = OwnerObservation::path(r"C:\Users\Contoso", true);
        assert_eq!(lookup_ownership(&[], &profile_root).orphan_name, None);

        let downloaded_file =
            OwnerObservation::path(r"C:\Users\Contoso\Downloads\widget.exe", false);
        assert_eq!(
            lookup_ownership(&[], &downloaded_file)
                .orphan_name
                .as_deref(),
            Some("widget")
        );

        let window = OwnerWindow {
            title: "Contoso Editor - Untitled".to_string(),
            process_id: 7,
            executable: None,
        };
        assert_eq!(
            lookup_ownership(&[], &OwnerObservation::from_window(&window))
                .orphan_name
                .as_deref(),
            Some("Contoso Editor")
        );
    }

    #[test]
    fn lookup_round_trips_through_json() {
        let lookup = lookup_ownership(
            &apps(),
            &OwnerObservation::path(r"C:\Program Files\Contoso\editor.exe", false),
        );
        let json = serde_json::to_string(&lookup).expect("serialize");
        let parsed: OwnershipLookup = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed, lookup);
        assert!(json.contains("\"evidence\":\"registered_install_location\""));
    }
}
