//! Read-only ownership lookup: match an observed file, folder, or window to
//! installed applications by registered install location and by name.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::InstalledApp;
use crate::leftover::OwnershipEvidence;
use crate::windows_path::NormalizedPath;

/// Read-only PE version metadata extracted from a Windows executable.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PeVersionInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_description: Option<String>,
}

impl PeVersionInfo {
    pub fn is_empty(&self) -> bool {
        self.company_name.is_none()
            && self.product_name.is_none()
            && self.file_description.is_none()
    }
}

/// Read-only parent-process clue for a picked window process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParentProcessInfo {
    pub process_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<PathBuf>,
}

/// Read-only metadata resolved from a Windows `.lnk` shortcut without invoking
/// shell resolution or repair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutInfo {
    pub shortcut_path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<PathBuf>,
    pub target_exists: bool,
}

/// A visible top-level window offered for ownership lookup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerWindow {
    pub title: String,
    pub process_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pe_info: Option<PeVersionInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_process: Option<ParentProcessInfo>,
    #[serde(default)]
    pub access_limited: bool,
}

impl OwnerWindow {
    pub fn new(title: impl Into<String>, process_id: u32, executable: Option<PathBuf>) -> Self {
        Self {
            title: title.into(),
            process_id,
            executable,
            class_name: None,
            pe_info: None,
            parent_process: None,
            access_limited: false,
        }
    }
}

/// What the user pointed unis at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OwnerObservation {
    Path {
        path: PathBuf,
        directory: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pe_info: Option<PeVersionInfo>,
    },
    Shortcut {
        shortcut: ShortcutInfo,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pe_info: Option<PeVersionInfo>,
    },
    Window {
        title: String,
        process_id: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        executable: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pe_info: Option<PeVersionInfo>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_process: Option<ParentProcessInfo>,
        #[serde(default)]
        access_limited: bool,
    },
}

impl OwnerObservation {
    pub fn path(path: impl Into<PathBuf>, directory: bool) -> Self {
        Self::Path {
            path: path.into(),
            directory,
            pe_info: None,
        }
    }

    pub fn path_with_pe(
        path: impl Into<PathBuf>,
        directory: bool,
        pe_info: Option<PeVersionInfo>,
    ) -> Self {
        Self::Path {
            path: path.into(),
            directory,
            pe_info,
        }
    }

    pub fn shortcut(shortcut: ShortcutInfo, pe_info: Option<PeVersionInfo>) -> Self {
        Self::Shortcut { shortcut, pe_info }
    }

    pub fn from_window(window: &OwnerWindow) -> Self {
        Self::Window {
            title: window.title.clone(),
            process_id: window.process_id,
            executable: window.executable.clone(),
            class_name: window.class_name.clone(),
            pe_info: window.pe_info.clone(),
            parent_process: window.parent_process.clone(),
            access_limited: window.access_limited,
        }
    }

    /// The primary file or folder represented by this observation (the resolved
    /// shortcut target when available, otherwise the shortcut itself).
    pub fn primary_path(&self) -> Option<&Path> {
        match self {
            Self::Path { path, .. } => Some(path),
            Self::Shortcut { shortcut, .. } => shortcut
                .target_path
                .as_deref()
                .or(Some(shortcut.shortcut_path.as_path())),
            Self::Window { executable, .. } => executable.as_deref(),
        }
    }

    /// Best existing path to highlight in Windows Explorer.
    pub fn reveal_path(&self) -> Option<&Path> {
        match self {
            Self::Path { path, .. } => Some(path),
            Self::Shortcut { shortcut, .. } => {
                if shortcut.target_exists
                    && let Some(target) = shortcut.target_path.as_deref()
                {
                    Some(target)
                } else {
                    Some(shortcut.shortcut_path.as_path())
                }
            }
            Self::Window { executable, .. } => executable.as_deref(),
        }
    }

    pub fn pe_info(&self) -> Option<&PeVersionInfo> {
        match self {
            Self::Path { pe_info, .. }
            | Self::Shortcut { pe_info, .. }
            | Self::Window { pe_info, .. } => pe_info.as_ref(),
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
    /// True when the observed path or process is a Windows system host or lives
    /// under a protected system directory (such as `System32` or `EdgeWebView`),
    /// so unis must refuse scanning or cleaning it directly.
    #[serde(default)]
    pub system_host: bool,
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
        if let Some(observed) = &observed_path
            && let Some(derived) = matching_derived_app_dir(app, observed)
        {
            matches.push(owner_match(
                app,
                OwnershipEvidence::VerifiedAssociation,
                derived,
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
    let system_host = is_system_host_observation(observation);
    OwnershipLookup {
        observation: observation.clone(),
        matches,
        orphan_name: (!system_host).then(|| orphan_name(observation)).flatten(),
        system_host,
    }
}

/// Whether the observation points at a Windows system host executable or a
/// protected Windows system directory that must never be offered for cleanup.
pub fn is_system_host_observation(observation: &OwnerObservation) -> bool {
    match observation {
        OwnerObservation::Path { path, .. } => is_system_host_path(path),
        OwnerObservation::Shortcut { shortcut, .. } => shortcut
            .target_path
            .as_deref()
            .is_some_and(is_system_host_path),
        OwnerObservation::Window { executable, .. } => {
            executable.as_deref().is_some_and(is_system_host_path)
        }
    }
}

/// Whether `path` points to a core Windows system directory or shared system
/// host process (such as `explorer.exe`, `rundll32.exe`, `svchost.exe`, or
/// `msedgewebview2.exe`).
pub fn is_system_host_path(path: &Path) -> bool {
    let Ok(normalized) = NormalizedPath::parse(path) else {
        return false;
    };
    let text = normalized.as_str();
    if normalized.is_filesystem_root() {
        return true;
    }
    if text.contains(r"\windows\")
        || text.ends_with(r"\windows")
        || text.contains(r"\system32\")
        || text.ends_with(r"\system32")
        || text.contains(r"\syswow64\")
        || text.ends_with(r"\syswow64")
        || text.contains(r"\winsxs\")
        || text.contains(r"\microsoft\edgewebview\")
        || text.contains(r"\windowsapps\microsoft.")
    {
        return true;
    }
    let Some(file_name) = normalized.file_name() else {
        return false;
    };
    matches!(
        file_name,
        "explorer.exe"
            | "svchost.exe"
            | "csrss.exe"
            | "dwm.exe"
            | "winlogon.exe"
            | "lsass.exe"
            | "smss.exe"
            | "services.exe"
            | "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "conhost.exe"
            | "windowsterminal.exe"
            | "rundll32.exe"
            | "wscript.exe"
            | "cscript.exe"
            | "msiexec.exe"
            | "regsvr32.exe"
            | "mshta.exe"
            | "taskhostw.exe"
            | "sihost.exe"
            | "shellexperiencehost.exe"
            | "searchhost.exe"
            | "startmenuexperiencehost.exe"
            | "applicationframehost.exe"
            | "runtimebroker.exe"
            | "dllhost.exe"
            | "msedgewebview2.exe"
            | "webviewhost.exe"
            | "smartscreen.exe"
            | "textinputhost.exe"
            | "ctfmon.exe"
    )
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
        OwnershipEvidence::VerifiedAssociation => 1,
        OwnershipEvidence::NameMatch => 2,
        _ => 3,
    }
}

fn matching_derived_app_dir(app: &InstalledApp, observed: &NormalizedPath) -> Option<String> {
    let mut candidate_files: Vec<PathBuf> = Vec::new();
    if let Some(icon) = app.display_icon.as_deref()
        && let Some(parsed) = crate::icon::parse_icon_location(icon)
    {
        candidate_files.push(parsed.path);
    }
    for cmd in [
        app.uninstall_string.as_deref(),
        app.quiet_uninstall_string.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(crate::uninstall::UninstallCommand::Exe { program, .. }) =
            crate::uninstall::parse(cmd)
        {
            candidate_files.push(PathBuf::from(program));
        }
    }
    for file in candidate_files {
        if is_system_host_path(&file) {
            continue;
        }
        let Some(parent) = file.parent() else {
            continue;
        };
        let Some(norm_dir) = normalize_derived_app_dir(parent) else {
            continue;
        };
        if norm_dir.is_same_or_ancestor_of(observed) {
            return Some(parent.to_string_lossy().to_string());
        }
    }
    None
}

fn normalize_derived_app_dir(dir: &Path) -> Option<NormalizedPath> {
    let normalized = NormalizedPath::parse(dir).ok()?;
    if normalized.is_filesystem_root() || is_system_host_path(dir) {
        return None;
    }
    let components: Vec<&std::ffi::OsStr> = dir
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    if components.is_empty() || is_user_profile_root(&components) {
        return None;
    }
    let leaf = components.last()?.to_str()?;
    if is_container_folder(leaf) {
        return None;
    }
    Some(normalized)
}

fn observation_path(observation: &OwnerObservation) -> Option<&Path> {
    observation.primary_path()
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
    let mut names = vec![app_name.to_string()];
    if let Some(base) = strip_display_version_and_arch(app_name) {
        names.push(base);
    }
    for candidate_name in &names {
        if let Some(product) = observation
            .pe_info()
            .and_then(|pe| pe.product_name.as_deref())
            && contains_app_name(product, candidate_name)
        {
            return Some(product.to_string());
        }
        let detail = match observation {
            OwnerObservation::Path { path, .. } => {
                matching_component(path, candidate_name).map(str::to_string)
            }
            OwnerObservation::Shortcut { shortcut, .. } => {
                if let Some(target) = shortcut.target_path.as_deref()
                    && let Some(component) = matching_component(target, candidate_name)
                {
                    Some(component.to_string())
                } else {
                    matching_component(&shortcut.shortcut_path, candidate_name).map(str::to_string)
                }
            }
            OwnerObservation::Window {
                title, executable, ..
            } => {
                if contains_app_name(title, candidate_name) {
                    Some(title.clone())
                } else {
                    executable
                        .as_deref()
                        .and_then(|path| matching_component(path, candidate_name))
                        .map(str::to_string)
                }
            }
        };
        if detail.is_some() {
            return detail;
        }
    }
    None
}

fn strip_display_version_and_arch(name: &str) -> Option<String> {
    let mut current = name.trim().to_string();
    loop {
        let trimmed = current.trim_end();
        if let Some(open) = trimmed.rfind('(')
            && trimmed.ends_with(')')
        {
            let inner = trimmed[open + 1..trimmed.len() - 1].trim().to_lowercase();
            if matches!(
                inner.as_str(),
                "x64" | "x86" | "64-bit" | "32-bit" | "arm64" | "win64" | "win32"
            ) {
                current = trimmed[..open].trim_end().to_string();
                continue;
            }
        }
        let mut parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() >= 2
            && let Some(last) = parts.last()
        {
            let cleaned = last.trim_matches(|ch: char| ch == '(' || ch == ')' || ch == '-');
            let no_v = cleaned
                .strip_prefix('v')
                .or_else(|| cleaned.strip_prefix('V'))
                .unwrap_or(cleaned);
            let is_ver = (no_v.contains('.') || no_v.len() < cleaned.len())
                && !no_v.is_empty()
                && no_v.chars().next().is_some_and(|ch| ch.is_ascii_digit())
                && no_v.chars().all(|ch| ch.is_ascii_digit() || ch == '.');
            if is_ver {
                parts.pop();
                current = parts.join(" ");
                continue;
            }
        }
        break;
    }
    let result = current.trim().to_string();
    (result.chars().count() >= 3
        && result.chars().any(char::is_alphabetic)
        && !result.eq_ignore_ascii_case(name.trim()))
    .then_some(result)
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
    if let Some(product) = observation
        .pe_info()
        .and_then(|pe| pe.product_name.as_deref())
        .map(str::trim)
        .filter(|name| name.chars().count() >= 3 && !is_container_folder(name))
    {
        return Some(product.to_string());
    }
    match observation {
        OwnerObservation::Path {
            path, directory, ..
        } => path_orphan_name(path, *directory),
        OwnerObservation::Shortcut { shortcut, .. } => shortcut
            .target_path
            .as_deref()
            .and_then(|target| path_orphan_name(target, false))
            .or_else(|| {
                shortcut
                    .shortcut_path
                    .file_stem()
                    .map(clean_name)
                    .filter(|name| !name.is_empty() && !is_container_folder(name))
            }),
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

        let window = OwnerWindow::new(
            "Contoso Editor - Untitled",
            42,
            Some(PathBuf::from(r"D:\Tools\editor.exe")),
        );
        let lookup = lookup_ownership(&apps(), &OwnerObservation::from_window(&window));
        assert_eq!(
            lookup.best().expect("match").evidence,
            OwnershipEvidence::NameMatch
        );
        assert_eq!(
            lookup.best().expect("match").detail,
            "Contoso Editor - Untitled"
        );

        let executable = OwnerWindow::new(
            "Untitled",
            42,
            Some(PathBuf::from(r"D:\Tools\Contoso Editor\editor.exe")),
        );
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

        let window = OwnerWindow::new("Contoso Editor - Untitled", 7, None);
        assert_eq!(
            lookup_ownership(&[], &OwnerObservation::from_window(&window))
                .orphan_name
                .as_deref(),
            Some("Contoso Editor")
        );
    }

    #[test]
    fn matches_shortcuts_via_resolved_target_and_handles_broken_shortcuts() {
        let valid = OwnerObservation::shortcut(
            ShortcutInfo {
                shortcut_path: PathBuf::from(r"C:\Users\Contoso\Desktop\Editor.lnk"),
                target_path: Some(PathBuf::from(r"C:\Program Files\Contoso\editor.exe")),
                arguments: Some("--silent".to_string()),
                working_dir: Some(PathBuf::from(r"C:\Program Files\Contoso")),
                target_exists: true,
            },
            Some(PeVersionInfo {
                company_name: Some("Contoso Corp".to_string()),
                product_name: Some("Contoso Editor".to_string()),
                file_description: None,
            }),
        );
        let lookup = lookup_ownership(&apps(), &valid);
        assert_eq!(
            lookup.best().expect("shortcut match").evidence,
            OwnershipEvidence::RegisteredInstallLocation
        );
        assert_eq!(lookup.best().unwrap().app_id, "registry:hklm:64:Contoso");
        assert!(!lookup.system_host);

        let broken = OwnerObservation::shortcut(
            ShortcutInfo {
                shortcut_path: PathBuf::from(r"C:\Users\Contoso\Desktop\OldWidget.lnk"),
                target_path: Some(PathBuf::from(r"C:\Program Files\OldWidget\widget.exe")),
                arguments: None,
                working_dir: None,
                target_exists: false,
            },
            None,
        );
        let broken_lookup = lookup_ownership(&apps(), &broken);
        assert!(broken_lookup.matches.is_empty());
        assert_eq!(broken_lookup.orphan_name.as_deref(), Some("OldWidget"));
        assert_eq!(
            broken.reveal_path(),
            Some(Path::new(r"C:\Users\Contoso\Desktop\OldWidget.lnk"))
        );
    }

    #[test]
    fn marks_windows_system_hosts_and_withholds_orphan_cleanup_name() {
        let rundll = OwnerWindow::new(
            "",
            555,
            Some(PathBuf::from(r"C:\Windows\System32\rundll32.exe")),
        );
        let lookup = lookup_ownership(&apps(), &OwnerObservation::from_window(&rundll));
        assert!(lookup.system_host);
        assert!(lookup.orphan_name.is_none());

        let webview = OwnerObservation::path(
            r"C:\Program Files (x86)\Microsoft\EdgeWebView\Application\124.0\msedgewebview2.exe",
            false,
        );
        let wv_lookup = lookup_ownership(&apps(), &webview);
        assert!(wv_lookup.system_host);
        assert!(wv_lookup.orphan_name.is_none());
    }

    #[test]
    fn matches_via_display_icon_directory_and_version_stripped_display_name() {
        let mut icon_only = installed("registry:hklm:64:Northwind", "Northwind Suite", None);
        icon_only.display_icon = Some(r"C:\Program Files\Northwind\bin\nw.exe,0".to_string());

        let mut versioned = installed("registry:hklm:64:ZipTool", "ZipTool 24.08 (x64)", None);
        versioned.uninstall_string = Some(r#""C:\Program Files\Other\unins000.exe""#.to_string());

        let apps = vec![icon_only, versioned];

        let via_icon = OwnerObservation::shortcut(
            ShortcutInfo {
                shortcut_path: PathBuf::from(r"C:\Users\Contoso\Desktop\Launch.lnk"),
                target_path: Some(PathBuf::from(r"C:\Program Files\Northwind\bin\helper.exe")),
                arguments: None,
                working_dir: None,
                target_exists: true,
            },
            None,
        );
        let lookup = lookup_ownership(&apps, &via_icon);
        let best = lookup.best().expect("derived icon dir match");
        assert_eq!(best.app_id, "registry:hklm:64:Northwind");
        assert_eq!(best.evidence, OwnershipEvidence::VerifiedAssociation);

        let via_versioned_name = OwnerObservation::shortcut(
            ShortcutInfo {
                shortcut_path: PathBuf::from(r"C:\Users\Contoso\Desktop\ZipTool.lnk"),
                target_path: Some(PathBuf::from(r"D:\Portable\ZipTool\tool.exe")),
                arguments: None,
                working_dir: None,
                target_exists: true,
            },
            None,
        );
        let ver_lookup = lookup_ownership(&apps, &via_versioned_name);
        let ver_best = ver_lookup.best().expect("version-stripped name match");
        assert_eq!(ver_best.app_id, "registry:hklm:64:ZipTool");
        assert_eq!(ver_best.evidence, OwnershipEvidence::NameMatch);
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
