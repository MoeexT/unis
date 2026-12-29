//! Pure leftover rules, snapshot planning and before/after evaluation.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::convert::Infallible;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::model::{AppSource, InstallScope, InstalledApp, RegistryHive, RegistryView};
use crate::snapshot::{
    RegistryKeyRef, RegistrySnapshotEntry, SnapshotDiff, UninstallSnapshot, diff_snapshots,
};
use crate::windows_path::{NormalizedPath, WindowsPathError};

pub const UNINSTALL_REGISTRY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
/// Application id used by reports produced by a global leftover scan.
pub const GLOBAL_SCAN_APP_ID: &str = "global";
/// Application name used by reports produced by a global leftover scan.
pub const GLOBAL_SCAN_APP_NAME: &str = "Global scan";

/// Standard Windows locations used to decide what may be cleaned automatically.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SystemLocations {
    pub windows_dir: Option<PathBuf>,
    pub program_files: Option<PathBuf>,
    pub program_files_x86: Option<PathBuf>,
    pub program_data: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
    pub roaming_app_data: Option<PathBuf>,
    pub user_profile: Option<PathBuf>,
    pub documents: Option<PathBuf>,
    pub desktop: Option<PathBuf>,
    pub downloads: Option<PathBuf>,
    pub public_desktop: Option<PathBuf>,
    pub start_menu: Option<PathBuf>,
    pub common_start_menu: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeftoverSource {
    InstallLocation,
    ApplicationData,
    Shortcut,
    UninstallRegistryKey,
    SoftwareRegistryKey,
    FileAssociation,
    ComRegistryKey,
    Service,
    StartupEntry,
    ScheduledTask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnershipEvidence {
    Unknown,
    NameMatch,
    RegisteredInstallLocation,
    RegisteredUninstallEntry,
    VerifiedAssociation,
    UserConfirmed,
}

impl OwnershipEvidence {
    pub fn is_strong(self) -> bool {
        !matches!(self, Self::Unknown | Self::NameMatch)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeftoverClass {
    SafeToClean,
    NeedsReview,
    Protected,
}

impl LeftoverClass {
    pub const ALL: [Self; 3] = [Self::SafeToClean, Self::NeedsReview, Self::Protected];

    pub fn index(self) -> usize {
        match self {
            Self::SafeToClean => 0,
            Self::NeedsReview => 1,
            Self::Protected => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeftoverReason {
    RegisteredInstallLocation,
    OwnedApplicationData,
    VerifiedShortcut,
    RegisteredUninstallKey,
    OwnedSoftwareKey,
    VerifiedFileAssociation,
    VerifiedComRegistration,
    OwnedService,
    OwnedStartupEntry,
    OwnedScheduledTask,
    UserConfirmed,
    NameMatchRequiresReview,
    OwnershipUnknown,
    PathNotObserved,
    OutsideAllowedRoots,
    SourceTargetMismatch,
    NotAShortcut,
    ProtectedRoot,
    ProtectedSystemDirectory,
    ProtectedUserDirectory,
    ProtectedApplicationData,
    ReparsePoint,
    NestedReparsePoint,
    InvalidPath,
    InvalidRegistryPath,
    ProtectedRegistryRoot,
    RegistryScopeNotAllowed,
    InvalidStartupValueName,
}

/// A filesystem or registry object a cleanup could target.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LeftoverTarget {
    FileSystem(PathBuf),
    RegistryKey(RegistryKeyRef),
    RegistryValue { key: RegistryKeyRef, name: String },
}

impl Serialize for LeftoverTarget {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        #[derive(Serialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum Repr<'a> {
            FileSystem {
                path: &'a PathBuf,
            },
            RegistryKey {
                key: &'a RegistryKeyRef,
            },
            RegistryValue {
                key: &'a RegistryKeyRef,
                name: &'a str,
            },
        }

        match self {
            Self::FileSystem(path) => Repr::FileSystem { path }.serialize(serializer),
            Self::RegistryKey(key) => Repr::RegistryKey { key }.serialize(serializer),
            Self::RegistryValue { key, name } => {
                Repr::RegistryValue { key, name }.serialize(serializer)
            }
        }
    }
}

impl<'de> Deserialize<'de> for LeftoverTarget {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum Repr {
            FileSystem { path: PathBuf },
            RegistryKey { key: RegistryKeyRef },
            RegistryValue { key: RegistryKeyRef, name: String },
        }

        Ok(match Repr::deserialize(deserializer)? {
            Repr::FileSystem { path } => Self::FileSystem(path),
            Repr::RegistryKey { key } => Self::RegistryKey(key),
            Repr::RegistryValue { key, name } => Self::RegistryValue { key, name },
        })
    }
}

impl LeftoverTarget {
    pub fn sort_key(&self) -> String {
        match self {
            Self::FileSystem(path) => NormalizedPath::parse(path)
                .map(|path| format!("fs:{}", path.as_str()))
                .unwrap_or_else(|_| format!("fs:{}", path.to_string_lossy().to_lowercase())),
            Self::RegistryKey(key) => format!(
                "reg:{}",
                key.key_id().unwrap_or_else(|| key.path.to_lowercase())
            ),
            Self::RegistryValue { key, name } => format!(
                "reg:{}:{}",
                key.key_id().unwrap_or_else(|| key.path.to_lowercase()),
                name.to_lowercase()
            ),
        }
    }
}

/// Reparse-point observations gathered without following links.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PathFacts {
    pub is_reparse_point: bool,
    pub contains_reparse_point: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftoverCandidate {
    pub target: LeftoverTarget,
    pub source: LeftoverSource,
    pub ownership: OwnershipEvidence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_facts: Option<PathFacts>,
}

impl LeftoverCandidate {
    pub fn filesystem(
        path: impl Into<PathBuf>,
        source: LeftoverSource,
        ownership: OwnershipEvidence,
        facts: PathFacts,
    ) -> Self {
        Self {
            target: LeftoverTarget::FileSystem(path.into()),
            source,
            ownership,
            path_facts: Some(facts),
        }
    }

    pub fn registry_key(
        key: RegistryKeyRef,
        source: LeftoverSource,
        ownership: OwnershipEvidence,
    ) -> Self {
        Self {
            target: LeftoverTarget::RegistryKey(key),
            source,
            ownership,
            path_facts: None,
        }
    }

    pub fn registry_value(
        key: RegistryKeyRef,
        name: impl Into<String>,
        source: LeftoverSource,
        ownership: OwnershipEvidence,
    ) -> Self {
        Self {
            target: LeftoverTarget::RegistryValue {
                key,
                name: name.into(),
            },
            source,
            ownership,
            path_facts: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassifiedLeftover {
    pub candidate: LeftoverCandidate,
    pub classification: LeftoverClass,
    pub reason: LeftoverReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_size_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotPlan {
    #[serde(default)]
    pub paths: Vec<PathSnapshotRoot>,
    #[serde(default)]
    pub registry: Vec<RegistrySnapshotRoot>,
    #[serde(default)]
    pub registry_values: Vec<RegistryValueSnapshotRoot>,
    #[serde(default = "default_capture_file_descendants")]
    pub capture_file_descendants: bool,
    #[serde(default = "default_capture_registry_descendants")]
    pub capture_registry_descendants: bool,
}

impl Default for SnapshotPlan {
    fn default() -> Self {
        Self {
            paths: Vec::new(),
            registry: Vec::new(),
            registry_values: Vec::new(),
            capture_file_descendants: true,
            capture_registry_descendants: true,
        }
    }
}

fn default_capture_file_descendants() -> bool {
    true
}

fn default_capture_registry_descendants() -> bool {
    true
}

impl SnapshotPlan {
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.registry.is_empty() && self.registry_values.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathSnapshotRoot {
    pub path: PathBuf,
    pub normalized_path: NormalizedPath,
    pub source: LeftoverSource,
    pub ownership: OwnershipEvidence,
}

impl PathSnapshotRoot {
    pub fn new(
        path: impl Into<PathBuf>,
        source: LeftoverSource,
        ownership: OwnershipEvidence,
    ) -> Result<Self, WindowsPathError> {
        let path = path.into();
        let normalized_path = NormalizedPath::parse(&path)?;
        Ok(Self {
            path,
            normalized_path,
            source,
            ownership,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistrySnapshotRoot {
    pub key: RegistryKeyRef,
    pub source: LeftoverSource,
    pub ownership: OwnershipEvidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryValueSnapshotRoot {
    pub key: RegistryKeyRef,
    pub name: String,
    pub source: LeftoverSource,
    pub ownership: OwnershipEvidence,
}

/// A registry key or value found by read-only discovery before plan capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryScanCandidate {
    pub key: RegistryKeyRef,
    pub value_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftoverReport {
    pub app_id: String,
    pub app_name: String,
    pub items: Vec<ClassifiedLeftover>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<SnapshotDiff>,
}

impl LeftoverReport {
    pub fn count(&self, classification: LeftoverClass) -> usize {
        self.items
            .iter()
            .filter(|item| item.classification == classification)
            .count()
    }
}

/// Classify one candidate against the safety rules.
pub fn classify_leftover(
    candidate: LeftoverCandidate,
    locations: &SystemLocations,
) -> ClassifiedLeftover {
    let verdict = match &candidate.target {
        LeftoverTarget::FileSystem(path) => classify_filesystem(&candidate, path, locations),
        LeftoverTarget::RegistryKey(key) => classify_registry(&candidate, key, None, locations),
        LeftoverTarget::RegistryValue { key, name } => {
            classify_registry(&candidate, key, Some(name), locations)
        }
    };
    ClassifiedLeftover {
        candidate,
        classification: verdict.classification,
        reason: verdict.reason,
        observed_size_bytes: None,
    }
}

/// Extracted product, vendor, and path clues used to guide bounded read-only
/// leftover discovery without relying solely on an exact display name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppScanIdentity {
    /// Product display names and derived variants (original name, version-stripped
    /// base name, install-folder leaf name).
    pub product_names: Vec<String>,
    /// Vendor/publisher names and parent-container folder names under allowed roots.
    pub vendor_names: Vec<String>,
    /// Candidate install directories inferred from `DisplayIcon` or `UninstallString`
    /// when `InstallLocation` is missing (always treated as weak name-match evidence).
    pub derived_install_roots: Vec<PathBuf>,
    /// Exact normalized anchor paths (such as registered install locations or
    /// observed executables/folders) used to match `.lnk` targets and scheduled
    /// task `<Command>` actions.
    pub anchor_paths: Vec<NormalizedPath>,
}

/// Extract product, vendor, and derived path clues from an installed app entry.
pub fn extract_app_scan_identity(
    app: &InstalledApp,
    locations: &SystemLocations,
) -> AppScanIdentity {
    let mut identity = AppScanIdentity::default();
    add_product_name_variants(&mut identity.product_names, &app.name);
    if let Some(leading) = leading_vendor_hint(&app.name) {
        push_unique_ci(&mut identity.vendor_names, leading);
    }

    if let Some(publisher) = &app.publisher {
        add_publisher_vendor_names(&mut identity.vendor_names, publisher);
    }

    if let Some(install_location) = &app.install_location {
        extract_clues_from_install_dir(install_location, locations, &mut identity, false);
        if let Ok(normalized) = NormalizedPath::parse(install_location)
            && !normalized.is_filesystem_root()
            && protected_filesystem_reason(&normalized, LeftoverSource::InstallLocation, locations)
                .is_none()
        {
            push_unique_anchor(&mut identity.anchor_paths, normalized);
        }
    }

    let collect_derived_root = app.install_location.is_none();
    if let Some(icon) = &app.display_icon
        && let Some(parsed) = crate::icon::parse_icon_location(icon)
        && let Some(dir) = infer_install_dir_from_file(&parsed.path, locations)
    {
        extract_clues_from_install_dir(&dir, locations, &mut identity, collect_derived_root);
    }

    for command_line in [
        app.uninstall_string.as_deref(),
        app.quiet_uninstall_string.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(crate::uninstall::UninstallCommand::Exe { program, .. }) =
            crate::uninstall::parse(command_line)
            && !is_generic_runner_executable(&program)
            && let Some(dir) = infer_install_dir_from_file(Path::new(&program), locations)
        {
            extract_clues_from_install_dir(&dir, locations, &mut identity, collect_derived_root);
        }
    }

    identity
}

/// Extract product and vendor container clues for a manual name-based scan.
pub fn extract_name_scan_identity(name: &str) -> AppScanIdentity {
    let mut identity = AppScanIdentity::default();
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return identity;
    }
    add_product_name_variants(&mut identity.product_names, trimmed);
    if let Some(leading) = leading_vendor_hint(trimmed) {
        push_unique_ci(&mut identity.vendor_names, leading);
    }
    identity
}

/// Extract product, vendor, install-root, and anchor-path clues from an
/// interactive target observation (dropped shortcut, file/folder, or picked window).
pub fn extract_observation_scan_identity(
    observation: &crate::owner::OwnerObservation,
    locations: &SystemLocations,
) -> AppScanIdentity {
    let mut identity = AppScanIdentity::default();
    if crate::owner::is_system_host_observation(observation) {
        return identity;
    }
    if let Some(pe) = observation.pe_info() {
        if let Some(product) = pe.product_name.as_deref() {
            let trimmed = product.trim();
            if trimmed.chars().count() >= 3 && !is_global_scan_ignored_name(trimmed) {
                add_product_name_variants(&mut identity.product_names, trimmed);
                if let Some(leading) = leading_vendor_hint(trimmed) {
                    push_unique_ci(&mut identity.vendor_names, leading);
                }
            }
        }
        if let Some(company) = pe.company_name.as_deref() {
            add_publisher_vendor_names(&mut identity.vendor_names, company);
        }
    }

    if let Some(primary) = observation.primary_path() {
        let is_dir = matches!(
            observation,
            crate::owner::OwnerObservation::Path {
                directory: true,
                ..
            }
        );
        if is_dir {
            extract_clues_from_install_dir(primary, locations, &mut identity, true);
            if let Ok(normalized) = NormalizedPath::parse(primary)
                && !normalized.is_filesystem_root()
                && protected_filesystem_reason(
                    &normalized,
                    LeftoverSource::InstallLocation,
                    locations,
                )
                .is_none()
            {
                push_unique_anchor(&mut identity.anchor_paths, normalized);
            }
            if let Some(leaf) = primary.file_name().and_then(|s| s.to_str())
                && is_guessable_folder_name(leaf)
                && !is_global_scan_ignored_name(leaf)
            {
                add_product_name_variants(&mut identity.product_names, leaf);
            }
        } else {
            if let Ok(normalized) = NormalizedPath::parse(primary)
                && !normalized.is_filesystem_root()
                && protected_filesystem_reason(
                    &normalized,
                    LeftoverSource::InstallLocation,
                    locations,
                )
                .is_none()
            {
                push_unique_anchor(&mut identity.anchor_paths, normalized);
            }
            if let Some(dir) = infer_install_dir_from_file(primary, locations) {
                extract_clues_from_install_dir(&dir, locations, &mut identity, true);
                if let Ok(normalized) = NormalizedPath::parse(&dir)
                    && !normalized.is_filesystem_root()
                    && protected_filesystem_reason(
                        &normalized,
                        LeftoverSource::InstallLocation,
                        locations,
                    )
                    .is_none()
                {
                    push_unique_anchor(&mut identity.anchor_paths, normalized);
                }
            } else if let Some(parent) = primary.parent()
                && let Some(parent_name) = parent.file_name().and_then(|s| s.to_str())
                && is_guessable_folder_name(parent_name)
                && !is_global_scan_ignored_name(parent_name)
            {
                add_product_name_variants(&mut identity.product_names, parent_name);
            }
            if let Some(stem) = primary.file_stem().and_then(|s| s.to_str())
                && is_guessable_folder_name(stem)
                && !is_global_scan_ignored_name(stem)
                && !is_generic_runner_executable(&primary.to_string_lossy())
            {
                add_product_name_variants(&mut identity.product_names, stem);
            }
        }
    }

    match observation {
        crate::owner::OwnerObservation::Shortcut { shortcut, .. } => {
            if let Some(stem) = shortcut.shortcut_path.file_stem().and_then(|s| s.to_str())
                && is_guessable_folder_name(stem)
                && !is_global_scan_ignored_name(stem)
            {
                add_product_name_variants(&mut identity.product_names, stem);
                if let Some(leading) = leading_vendor_hint(stem) {
                    push_unique_ci(&mut identity.vendor_names, leading);
                }
            }
        }
        crate::owner::OwnerObservation::Window { title, .. } => {
            if identity.product_names.is_empty()
                && let Some(prefix) = title
                    .split(" - ")
                    .next()
                    .map(str::trim)
                    .filter(|name| is_guessable_folder_name(name))
            {
                add_product_name_variants(&mut identity.product_names, prefix);
            }
        }
        crate::owner::OwnerObservation::Path { .. } => {}
    }

    identity
}

/// Build an initial read-only association scan plan anchored on an interactive
/// target observation (dropped shortcut, file/folder, or picked window).
/// Every discovered candidate stays `NeedsReview` so nothing is auto-selected.
pub fn build_observation_scan_plan(
    observation: &crate::owner::OwnerObservation,
    identity: &AppScanIdentity,
    locations: &SystemLocations,
) -> (String, String, SnapshotPlan) {
    let display_name = identity
        .product_names
        .first()
        .cloned()
        .or_else(|| {
            observation
                .primary_path()
                .and_then(|path| path.file_stem().or_else(|| path.file_name()))
                .map(|name| name.to_string_lossy().to_string())
        })
        .unwrap_or_else(|| "Target".to_string());
    let app_id = format!("assoc:{}", display_name.to_lowercase());
    let mut plan = SnapshotPlan {
        capture_file_descendants: false,
        capture_registry_descendants: false,
        ..SnapshotPlan::default()
    };
    if crate::owner::is_system_host_observation(observation) {
        return (app_id, display_name, plan);
    }

    let mut builder = PlanBuilder::new(&mut plan);
    if let crate::owner::OwnerObservation::Shortcut { shortcut, .. } = observation {
        builder.add_path_root(
            shortcut.shortcut_path.clone(),
            LeftoverSource::Shortcut,
            OwnershipEvidence::NameMatch,
            locations,
        );
    }
    for root in &identity.derived_install_roots {
        builder.add_path_root(
            root.clone(),
            LeftoverSource::InstallLocation,
            OwnershipEvidence::NameMatch,
            locations,
        );
    }
    for product in &identity.product_names {
        let name_plan = build_name_scan_plan(product, locations);
        for root in name_plan.paths {
            builder.add_path_root(
                root.path,
                root.source,
                OwnershipEvidence::NameMatch,
                locations,
            );
        }
        for root in name_plan.registry {
            builder.add_registry_root(root.key, root.source, OwnershipEvidence::NameMatch);
        }
        for root in name_plan.registry_values {
            builder.add_registry_value_root(
                root.key,
                root.name,
                root.source,
                OwnershipEvidence::NameMatch,
            );
        }
    }
    drop(builder);
    (app_id, display_name, plan)
}

fn push_unique_anchor(anchors: &mut Vec<NormalizedPath>, candidate: NormalizedPath) {
    if !anchors
        .iter()
        .any(|existing| existing.as_str() == candidate.as_str())
    {
        anchors.push(candidate);
    }
}

/// One `<Exec>` action parsed from a Windows Task Scheduler XML file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTaskAction {
    pub command: String,
    pub arguments: Option<String>,
}

/// Read-only `.lnk` shortcut entry discovered under Desktop or Start Menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredShortcut {
    pub shortcut_path: PathBuf,
    pub target_path: Option<PathBuf>,
    pub arguments: Option<String>,
}

/// Read-only scheduled task XML entry discovered under `System32\Tasks`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredScheduledTask {
    pub task_path: PathBuf,
    pub relative_name: String,
    pub actions: Vec<ParsedTaskAction>,
}

/// Desktop and Start Menu roots searched (up to 2 levels) for `.lnk` shortcuts.
pub fn shortcut_discovery_roots(locations: &SystemLocations) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut seen = BTreeSet::new();
    let candidates = [
        locations.desktop.clone(),
        locations.public_desktop.clone(),
        locations
            .start_menu
            .as_ref()
            .map(|dir| dir.join("Programs")),
        locations
            .common_start_menu
            .as_ref()
            .map(|dir| dir.join("Programs")),
    ];
    for root in candidates.into_iter().flatten() {
        let key = NormalizedPath::parse(&root)
            .map(|path| path.as_str().to_string())
            .unwrap_or_else(|_| root.to_string_lossy().to_lowercase());
        if seen.insert(key) {
            roots.push(root);
        }
    }
    roots
}

/// `%SystemRoot%\System32\Tasks` root searched (up to 2 levels, skipping `Microsoft`).
pub fn scheduled_tasks_root(locations: &SystemLocations) -> Option<PathBuf> {
    locations
        .windows_dir
        .as_ref()
        .map(|windows| windows.join("System32").join("Tasks"))
}

/// Parse `<Command>` and optional `<Arguments>` values from a Windows Task
/// Scheduler XML payload (handling UTF-16LE/BE with or without BOM and UTF-8).
pub fn extract_task_exec_commands(raw_bytes: &[u8]) -> Vec<ParsedTaskAction> {
    let Some(text) = decode_task_xml(raw_bytes) else {
        return Vec::new();
    };
    let lower = text.to_ascii_lowercase();
    let mut actions = Vec::new();
    let mut cursor = 0usize;
    const MAX_ACTIONS: usize = 32;
    while actions.len() < MAX_ACTIONS {
        let Some(start_rel) = find_xml_open_tag(&lower[cursor..], "exec") else {
            break;
        };
        let block_start = cursor + start_rel;
        let Some(end_rel) = lower[block_start..].find("</exec>") else {
            break;
        };
        let block = &text[block_start..block_start + end_rel];
        let block_lower = &lower[block_start..block_start + end_rel];
        if let Some(command) = extract_xml_tag_text(block, block_lower, "command") {
            let trimmed = unescape_xml_entities(command.trim());
            if !trimmed.is_empty() {
                let arguments = extract_xml_tag_text(block, block_lower, "arguments")
                    .map(|args| unescape_xml_entities(args.trim()))
                    .filter(|args| !args.is_empty());
                actions.push(ParsedTaskAction {
                    command: trimmed,
                    arguments,
                });
            }
        }
        cursor = block_start + end_rel + "</exec>".len();
    }
    actions
}

fn decode_task_xml(raw: &[u8]) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with(&[0xFF, 0xFE]) {
        return decode_utf16(&raw[2..], true);
    }
    if raw.starts_with(&[0xFE, 0xFF]) {
        return decode_utf16(&raw[2..], false);
    }
    if raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Some(String::from_utf8_lossy(&raw[3..]).into_owned());
    }
    // Windows Task Scheduler XML is often UTF-16LE without BOM; detect NUL interleaving.
    let sample_len = raw.len().min(64);
    let odd_nulls = raw[..sample_len]
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|&&b| b == 0)
        .count();
    let even_nulls = raw[..sample_len]
        .iter()
        .step_by(2)
        .filter(|&&b| b == 0)
        .count();
    if sample_len >= 8 && odd_nulls >= sample_len / 4 && even_nulls == 0 {
        return decode_utf16(raw, true);
    }
    if sample_len >= 8 && even_nulls >= sample_len / 4 && odd_nulls == 0 {
        return decode_utf16(raw, false);
    }
    Some(String::from_utf8_lossy(raw).into_owned())
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Option<String> {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for &[lo, hi] in bytes.as_chunks::<2>().0 {
        let unit = if little_endian {
            u16::from_le_bytes([lo, hi])
        } else {
            u16::from_be_bytes([lo, hi])
        };
        units.push(unit);
    }
    Some(String::from_utf16_lossy(&units))
}

fn find_xml_open_tag(haystack_lower: &str, tag: &str) -> Option<usize> {
    let pattern = format!("<{tag}");
    let mut offset = 0usize;
    while let Some(pos) = haystack_lower[offset..].find(&pattern) {
        let start = offset + pos;
        let after_name = start + pattern.len();
        let next_byte = haystack_lower.as_bytes().get(after_name).copied();
        if matches!(next_byte, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')) {
            let close = haystack_lower[after_name..].find('>')?;
            return Some(after_name + close + 1);
        }
        offset = after_name;
    }
    None
}

fn extract_xml_tag_text<'a>(block: &'a str, block_lower: &str, tag: &str) -> Option<&'a str> {
    let start = find_xml_open_tag(block_lower, tag)?;
    let end_tag = format!("</{tag}>");
    let end_rel = block_lower[start..].find(&end_tag)?;
    Some(&block[start..start + end_rel])
}

fn unescape_xml_entities(input: &str) -> String {
    input
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Whether a parsed task action points at any normalized anchor path.
pub fn task_action_references_anchors(
    action: &ParsedTaskAction,
    anchors: &[NormalizedPath],
    locations: &SystemLocations,
) -> bool {
    if anchors.is_empty() {
        return false;
    }
    let expanded_cmd = expand_location_vars(&action.command, locations);
    let cleaned_cmd = expanded_cmd.trim().trim_matches('"');
    if let Ok(cmd_norm) = NormalizedPath::parse(Path::new(cleaned_cmd))
        && anchors
            .iter()
            .any(|anchor| anchor.is_same_or_ancestor_of(&cmd_norm))
    {
        return true;
    }
    if let Some(args) = &action.arguments {
        let expanded_args = expand_location_vars(args, locations).to_lowercase();
        for anchor in anchors {
            let anchor_str = anchor.as_str().trim_end_matches('\\');
            if anchor_str.len() > 3 && expanded_args.contains(anchor_str) {
                return true;
            }
        }
    }
    false
}

fn expand_location_vars(raw: &str, locations: &SystemLocations) -> String {
    let mut out = raw.to_string();
    let pairs: [(&str, Option<&PathBuf>); 7] = [
        ("%programfiles%", locations.program_files.as_ref()),
        ("%programfiles(x86)%", locations.program_files_x86.as_ref()),
        ("%programdata%", locations.program_data.as_ref()),
        ("%localappdata%", locations.local_app_data.as_ref()),
        ("%appdata%", locations.roaming_app_data.as_ref()),
        ("%userprofile%", locations.user_profile.as_ref()),
        ("%systemroot%", locations.windows_dir.as_ref()),
    ];
    for (needle, value) in pairs {
        let Some(path) = value else {
            continue;
        };
        let replacement = path.to_string_lossy();
        loop {
            let lower = out.to_ascii_lowercase();
            let Some(pos) = lower.find(needle) else {
                break;
            };
            out.replace_range(pos..pos + needle.len(), &replacement);
        }
    }
    // Also expand %windir% alias if present.
    if let Some(windows) = locations.windows_dir.as_ref() {
        let replacement = windows.to_string_lossy();
        loop {
            let lower = out.to_ascii_lowercase();
            let Some(pos) = lower.find("%windir%") else {
                break;
            };
            out.replace_range(pos..pos + "%windir%".len(), &replacement);
        }
    }
    out
}

/// Add discovered `.lnk` shortcuts matching the identity or anchor paths into
/// the snapshot plan. Shortcuts whose target lives inside an anchor path get
/// `VerifiedAssociation` when `allow_verified` is true.
pub fn extend_plan_with_discovered_shortcuts(
    plan: &mut SnapshotPlan,
    shortcuts: &[DiscoveredShortcut],
    identity: &AppScanIdentity,
    allow_verified: bool,
    locations: &SystemLocations,
) {
    let mut builder = PlanBuilder::new(plan);
    for shortcut in shortcuts {
        let target_matches_anchor = shortcut
            .target_path
            .as_deref()
            .and_then(|target| NormalizedPath::parse(target).ok())
            .is_some_and(|norm| {
                identity
                    .anchor_paths
                    .iter()
                    .any(|anchor| anchor.is_same_or_ancestor_of(&norm))
            });
        let args_match_anchor = shortcut.arguments.as_deref().is_some_and(|args| {
            let lower = args.to_lowercase();
            identity.anchor_paths.iter().any(|anchor| {
                let s = anchor.as_str().trim_end_matches('\\');
                s.len() > 3 && lower.contains(s)
            })
        });
        if target_matches_anchor || args_match_anchor {
            let evidence = if allow_verified {
                OwnershipEvidence::VerifiedAssociation
            } else {
                OwnershipEvidence::NameMatch
            };
            builder.add_path_root(
                shortcut.shortcut_path.clone(),
                LeftoverSource::Shortcut,
                evidence,
                locations,
            );
            continue;
        }
        let stem_matches = shortcut
            .shortcut_path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|stem| matches_product_name(stem, identity, false));
        let target_name_matches = shortcut
            .target_path
            .as_deref()
            .and_then(|target| target.file_stem().and_then(|s| s.to_str()))
            .is_some_and(|stem| {
                !is_generic_runner_executable(&format!("{stem}.exe"))
                    && matches_product_name(stem, identity, false)
            });
        if stem_matches || target_name_matches {
            builder.add_path_root(
                shortcut.shortcut_path.clone(),
                LeftoverSource::Shortcut,
                OwnershipEvidence::NameMatch,
                locations,
            );
        }
    }
}

/// Add discovered `System32\Tasks` entries matching anchor paths or identity
/// names into the snapshot plan (always skipping `Microsoft` subtree).
pub fn extend_plan_with_discovered_tasks(
    plan: &mut SnapshotPlan,
    tasks: &[DiscoveredScheduledTask],
    identity: &AppScanIdentity,
    allow_verified: bool,
    locations: &SystemLocations,
) {
    let mut builder = PlanBuilder::new(plan);
    for task in tasks {
        if task
            .relative_name
            .split('\\')
            .next()
            .is_some_and(|first| first.eq_ignore_ascii_case("microsoft"))
        {
            continue;
        }
        let action_matches_anchor = task.actions.iter().any(|action| {
            task_action_references_anchors(action, &identity.anchor_paths, locations)
        });
        if action_matches_anchor {
            let evidence = if allow_verified {
                OwnershipEvidence::VerifiedAssociation
            } else {
                OwnershipEvidence::NameMatch
            };
            builder.add_path_root(
                task.task_path.clone(),
                LeftoverSource::ScheduledTask,
                evidence,
                locations,
            );
            continue;
        }
        let segments: Vec<&str> = task
            .relative_name
            .split('\\')
            .filter(|s| !s.is_empty())
            .collect();
        let name_matches = match segments.as_slice() {
            [leaf] => matches_product_name(leaf, identity, false),
            [container, leaf, ..] => {
                let in_vendor = matches_vendor_name(container, identity);
                matches_product_name(container, identity, false)
                    || matches_product_name(leaf, identity, in_vendor)
            }
            [] => false,
        };
        if name_matches {
            builder.add_path_root(
                task.task_path.clone(),
                LeftoverSource::ScheduledTask,
                OwnershipEvidence::NameMatch,
                locations,
            );
        }
    }
}

/// Build the file and registry roots worth observing before and after uninstalling.
pub fn build_snapshot_plan(app: &InstalledApp, locations: &SystemLocations) -> SnapshotPlan {
    let mut plan = SnapshotPlan::default();
    let identity = extract_app_scan_identity(app, locations);

    if let Some(path) = &app.install_location {
        add_path_root(
            &mut plan,
            path.clone(),
            LeftoverSource::InstallLocation,
            OwnershipEvidence::RegisteredInstallLocation,
            locations,
        );
    } else {
        for derived in &identity.derived_install_roots {
            add_path_root(
                &mut plan,
                derived.clone(),
                LeftoverSource::InstallLocation,
                OwnershipEvidence::NameMatch,
                locations,
            );
        }
    }

    match &app.source {
        AppSource::Registry { hive, view, key } => {
            add_uninstall_registry_root(
                &mut plan,
                *hive,
                *view,
                key,
                OwnershipEvidence::RegisteredUninstallEntry,
            );
        }
        AppSource::Msi { product_code } => {
            let (hives, views) = match app.install_scope {
                InstallScope::Machine => (
                    &[RegistryHive::LocalMachine][..],
                    &[RegistryView::Registry64, RegistryView::Registry32][..],
                ),
                InstallScope::CurrentUser => (
                    &[RegistryHive::CurrentUser][..],
                    &[RegistryView::Registry64][..],
                ),
            };
            for hive in hives {
                for view in views {
                    add_uninstall_registry_root(
                        &mut plan,
                        *hive,
                        *view,
                        product_code,
                        OwnershipEvidence::RegisteredUninstallEntry,
                    );
                }
            }
        }
        AppSource::Appx { .. } => {}
    }

    for name in &identity.product_names {
        add_name_match_roots(&mut plan, name, locations);
        add_name_match_shortcuts(&mut plan, name, locations);
        add_name_match_registry_roots(&mut plan, name);
        add_name_match_scheduled_task(&mut plan, name, locations);
    }

    plan
}

/// Build a best-effort plan for an application that is no longer listed as installed.
///
/// Every candidate is a name match and therefore requires explicit review.
pub fn build_name_scan_plan(name: &str, locations: &SystemLocations) -> SnapshotPlan {
    let mut plan = SnapshotPlan {
        capture_file_descendants: false,
        capture_registry_descendants: false,
        ..SnapshotPlan::default()
    };
    let name = name.trim();
    if !is_guessable_folder_name(name) {
        return plan;
    }
    add_name_match_install_roots(&mut plan, name, locations);
    add_name_match_roots(&mut plan, name, locations);
    add_name_match_shortcuts(&mut plan, name, locations);
    add_name_match_registry_roots(&mut plan, name);
    add_name_match_scheduled_task(&mut plan, name, locations);
    plan
}

/// Build a scan plan from a registry application identifier for an app that is
/// no longer listed as installed.
pub fn build_registry_scan_plan(
    hive: RegistryHive,
    view: RegistryView,
    key_name: &str,
    locations: &SystemLocations,
) -> SnapshotPlan {
    let mut plan = SnapshotPlan {
        capture_file_descendants: false,
        capture_registry_descendants: false,
        ..SnapshotPlan::default()
    };
    add_uninstall_registry_root(
        &mut plan,
        hive,
        view,
        key_name,
        OwnershipEvidence::RegisteredUninstallEntry,
    );
    add_app_software_registry_root(
        &mut plan,
        hive,
        view,
        key_name,
        OwnershipEvidence::NameMatch,
    );
    add_name_match_roots(&mut plan, key_name, locations);
    add_name_match_shortcuts(&mut plan, key_name, locations);
    add_name_match_registry_roots(&mut plan, key_name);
    add_name_match_scheduled_task(&mut plan, key_name, locations);
    plan
}

/// Directory roots probed by a global leftover scan, in deterministic order.
pub fn global_scan_roots(locations: &SystemLocations) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for root in [&locations.program_files, &locations.program_files_x86]
        .into_iter()
        .flatten()
    {
        push_unique_root(&mut roots, root.clone());
    }
    if let Some(local) = &locations.local_app_data {
        push_unique_root(&mut roots, local.join("Programs"));
        push_unique_root(&mut roots, local.clone());
    }
    for root in [&locations.roaming_app_data, &locations.program_data]
        .into_iter()
        .flatten()
    {
        push_unique_root(&mut roots, root.clone());
    }
    roots
}

fn push_unique_root(roots: &mut Vec<PathBuf>, root: PathBuf) {
    if roots.iter().any(|existing| existing == &root) {
        return;
    }
    roots.push(root);
}

/// Pick folder names discovered on this PC that do not belong to an installed
/// app or a known system container, sorted case-insensitively and deduplicated.
pub fn select_global_scan_names(installed: &[InstalledApp], discovered: &[String]) -> Vec<String> {
    let installed_tokens: Vec<HashSet<String>> = installed
        .iter()
        .map(installed_app_tokens)
        .filter(|tokens| !tokens.is_empty())
        .collect();
    let mut names = BTreeMap::new();
    for raw in discovered {
        let name = raw.trim();
        if is_global_scan_ignored_name(name) || is_owned_by_installed_apps(name, &installed_tokens)
        {
            continue;
        }
        names
            .entry(name.to_lowercase())
            .or_insert_with(|| name.to_string());
    }
    names.into_values().collect()
}

/// Build a best-effort plan for folder names that look like leftovers of apps
/// that are no longer installed. Every candidate is a name match.
pub fn build_global_scan_plan(
    installed: &[InstalledApp],
    discovered: &[String],
    locations: &SystemLocations,
) -> SnapshotPlan {
    let mut plan = SnapshotPlan {
        capture_file_descendants: false,
        capture_registry_descendants: false,
        ..SnapshotPlan::default()
    };
    let mut builder = PlanBuilder::new(&mut plan);
    for name in select_global_scan_names(installed, discovered) {
        let name_plan = build_name_scan_plan(&name, locations);
        for root in name_plan.paths {
            builder.add_path_root(root.path, root.source, root.ownership, locations);
        }
        for root in name_plan.registry {
            builder.add_registry_root(root.key, root.source, root.ownership);
        }
        for root in name_plan.registry_values {
            builder.add_registry_value_root(root.key, root.name, root.source, root.ownership);
        }
    }
    drop(builder);
    plan
}

/// Build a lightweight snapshot plan targeting only the given preview items so
/// a cached or stale review can verify whether selected targets still exist
/// without re-scanning unrelated directories or registry trees.
pub fn build_verification_plan(
    items: &[crate::leftover_preview::LeftoverPreviewItem],
) -> SnapshotPlan {
    let mut plan = SnapshotPlan {
        capture_file_descendants: false,
        capture_registry_descendants: false,
        ..SnapshotPlan::default()
    };
    let mut seen_paths = BTreeSet::new();
    let mut seen_keys = HashSet::new();
    let mut seen_values = HashSet::new();
    for item in items {
        match &item.target {
            LeftoverTarget::FileSystem(path) => {
                if let Ok(normalized_path) = NormalizedPath::parse(path)
                    && seen_paths.insert(normalized_path.as_str().to_string())
                {
                    plan.paths.push(PathSnapshotRoot {
                        path: path.clone(),
                        normalized_path,
                        source: item.source,
                        ownership: item.ownership,
                    });
                }
            }
            LeftoverTarget::RegistryKey(key) => {
                if let Some(key_id) = key.key_id()
                    && seen_keys.insert(key_id)
                {
                    plan.registry.push(RegistrySnapshotRoot {
                        key: key.clone(),
                        source: item.source,
                        ownership: item.ownership,
                    });
                }
            }
            LeftoverTarget::RegistryValue { key, name } => {
                if let Some(key_id) = key.key_id()
                    && seen_values.insert(format!("{key_id}\0{}", name.to_lowercase()))
                {
                    plan.registry_values.push(RegistryValueSnapshotRoot {
                        key: key.clone(),
                        name: name.clone(),
                        source: item.source,
                        ownership: item.ownership,
                    });
                }
            }
        }
    }
    plan
}

/// Build the lowercase text terms used for bounded registry discovery.
pub fn scan_search_terms(names: &[String], plan: &SnapshotPlan) -> Vec<String> {
    let mut terms = name_search_terms(names, true);
    for root in &plan.paths {
        let path = root.normalized_path.as_str().trim_end_matches('\\');
        if path.len() > 3 {
            terms.insert(path.to_string());
        }
    }
    terms.into_iter().collect()
}

/// Build registry discovery terms from an extracted app identity and plan.
pub fn scan_search_terms_for_identity(
    identity: &AppScanIdentity,
    plan: &SnapshotPlan,
) -> Vec<String> {
    scan_search_terms(&identity.product_names, plan)
}

/// Build registry discovery terms for a global scan.
///
/// A global scan receives many unrelated folder names at once. Splitting those
/// names into short tokens makes vendor words such as "microsoft" behave like a
/// substring filter across every COM registration, service, and file class.
/// Adding every planned path for every name likewise multiplies the term list
/// past the bounded registry search cap and crowds out the names themselves.
/// Global discovery therefore searches by the full discovered name and its
/// compact form, while exact-name scans keep token expansion and paths.
pub fn scan_global_search_terms(names: &[String]) -> Vec<String> {
    name_search_terms(names, false)
        .into_iter()
        .filter(|term| compact_name(term).chars().count() >= 4)
        .collect()
}

fn name_search_terms(names: &[String], include_tokens: bool) -> BTreeSet<String> {
    let mut terms = BTreeSet::new();
    for raw in names {
        let name = raw.trim();
        if name.is_empty() || is_global_scan_ignored_name(name) {
            continue;
        }
        let tokens = name_tokens(name);
        let compact = compact_name(name);
        let has_alpha = compact.chars().any(char::is_alphabetic);
        if tokens.is_empty() && !(has_alpha && compact.chars().count() >= 4) {
            continue;
        }
        terms.insert(name.to_lowercase());
        if compact.chars().count() >= 3 {
            terms.insert(compact);
        }
        for variant in numeral_swapped_variants(name) {
            terms.insert(variant.to_lowercase());
            let variant_compact = compact_name(&variant);
            if variant_compact.chars().count() >= 3 {
                terms.insert(variant_compact);
            }
        }
        if include_tokens {
            terms.extend(tokens.into_iter().filter(|token| {
                token.chars().count() >= 3 && !token.chars().all(|ch| ch.is_ascii_digit())
            }));
        }
    }
    terms
}

/// Whether a discovered directory or registry key name matches one of the
/// identity's product names after normalization.
///
/// When `in_vendor_container` is `true`, the candidate lives directly beneath a
/// matched vendor container (depth 2), so stripping the leading vendor prefix
/// from the product name is also permitted.
pub fn matches_product_name(
    candidate: &str,
    identity: &AppScanIdentity,
    in_vendor_container: bool,
) -> bool {
    let candidate = candidate.trim();
    if !is_guessable_folder_name(candidate) || is_global_scan_ignored_name(candidate) {
        return false;
    }
    let cand_tokens = canonical_tokens(candidate);
    let cand_compact: String = cand_tokens.concat();
    if cand_compact.chars().count() < 3 || !cand_compact.chars().any(char::is_alphabetic) {
        return false;
    }

    for product in &identity.product_names {
        let prod_tokens = canonical_tokens(product);
        if matches_canonical_product(&cand_tokens, &cand_compact, &prod_tokens) {
            return true;
        }
        if in_vendor_container {
            for vendor in &identity.vendor_names {
                let vend_tokens = raw_alnum_tokens(vendor);
                if !vend_tokens.is_empty()
                    && prod_tokens.len() > vend_tokens.len()
                    && prod_tokens[..vend_tokens.len()] == vend_tokens[..]
                {
                    let without_vendor = &prod_tokens[vend_tokens.len()..];
                    if matches_vendor_scoped_product(&cand_tokens, &cand_compact, without_vendor) {
                        return true;
                    }
                }
            }
            if let Some(base_tokens) = strip_trailing_numeral_token(&prod_tokens)
                && has_distinctive_base_token(base_tokens)
                && matches_canonical_product(&cand_tokens, &cand_compact, base_tokens)
            {
                return true;
            }
        }
    }
    false
}

/// Whether a top-level folder or `Software` key name looks like a vendor
/// container belonging to the identity. Matching a vendor container only
/// authorizes inspecting its direct children (depth 2); it never marks the
/// container itself for cleanup.
pub fn matches_vendor_name(candidate: &str, identity: &AppScanIdentity) -> bool {
    let candidate = candidate.trim();
    if !is_safe_single_segment(candidate) || is_system_only_container(candidate) {
        return false;
    }
    let cand_tokens = raw_alnum_tokens(candidate);
    let cand_compact: String = cand_tokens.concat();
    if cand_compact.chars().count() < 3 || !cand_compact.chars().any(char::is_alphabetic) {
        return false;
    }
    if is_generic_name_token(&cand_compact) {
        return false;
    }

    for vendor in &identity.vendor_names {
        let vend_tokens = raw_alnum_tokens(vendor);
        let vend_compact: String = vend_tokens.concat();
        if vend_compact.chars().count() < 3 {
            continue;
        }
        if cand_compact == vend_compact {
            return true;
        }
        if !cand_tokens.is_empty()
            && vend_tokens.len() >= cand_tokens.len()
            && vend_tokens[..cand_tokens.len()] == cand_tokens[..]
        {
            return true;
        }
        if cand_compact.chars().count() >= 4
            && vend_compact.chars().count() >= 4
            && (vend_compact.starts_with(&cand_compact) || cand_compact.starts_with(&vend_compact))
        {
            return true;
        }
    }
    false
}

/// Whether a top-level folder under an allow-listed root should be skipped when
/// enumerating depth-2 candidate containers for a targeted scan.
pub fn is_filesystem_container_ignored(name: &str, identity: &AppScanIdentity) -> bool {
    let trimmed = name.trim();
    if !is_safe_single_segment(trimmed) || is_system_only_container(trimmed) {
        return true;
    }
    if trimmed.eq_ignore_ascii_case("microsoft") {
        return !matches_vendor_name(trimmed, identity);
    }
    is_global_scan_ignored_name(trimmed)
}

/// Whether a top-level subkey under `HKCU\Software` or `HKLM\Software` should
/// be skipped during bounded 1–2 level software key discovery.
pub fn is_software_container_ignored(name: &str, identity: &AppScanIdentity) -> bool {
    let trimmed = name.trim();
    if !is_safe_single_segment(trimmed) {
        return true;
    }
    let lower = trimmed.to_lowercase();
    if matches!(
        lower.as_str(),
        "classes"
            | "clients"
            | "odbc"
            | "policies"
            | "registeredapplications"
            | "wow6432node"
            | "windows"
            | "windows nt"
            | "unis"
    ) {
        return true;
    }
    if lower == "microsoft" {
        return !matches_vendor_name(trimmed, identity);
    }
    is_global_scan_ignored_name(trimmed)
}

fn is_safe_single_segment(name: &str) -> bool {
    !name.is_empty() && !matches!(name, "." | "..") && !name.contains(['\\', '/', '\0', ':'])
}

/// Whether a depth-2 subkey inside `Software\Microsoft` must never be probed.
pub fn is_protected_microsoft_software_child(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    matches!(
        lower.as_str(),
        "windows"
            | "windows nt"
            | "windows defender"
            | "windowsupdate"
            | "windows security"
            | "policies"
            | "cryptography"
            | "systemcertificates"
            | "enterprisecertificates"
            | "protectedstorage"
            | "internet explorer"
            | "netframework"
            | "ole"
            | "rpc"
            | "wbem"
    )
}

/// Add discovered filesystem directories safely into a snapshot plan, respecting
/// protected paths and ancestor/descendant deduplication.
pub fn extend_plan_with_discovered_paths(
    plan: &mut SnapshotPlan,
    paths: &[(PathBuf, LeftoverSource)],
    ownership: OwnershipEvidence,
    locations: &SystemLocations,
) {
    let mut builder = PlanBuilder::new(plan);
    for (path, source) in paths {
        builder.add_path_root(path.clone(), *source, ownership, locations);
    }
}

/// Add discovered `Software` registry keys safely into a snapshot plan.
pub fn extend_plan_with_discovered_software_keys(
    plan: &mut SnapshotPlan,
    keys: &[RegistryKeyRef],
    ownership: OwnershipEvidence,
) {
    let mut builder = PlanBuilder::new(plan);
    for key in keys {
        let Some(normalized) = key.normalized_path() else {
            continue;
        };
        if normalized.split('\\').count() < 2
            || is_protected_registry_path(&normalized)
            || !is_app_software_key(&normalized)
        {
            continue;
        }
        builder.add_registry_root(key.clone(), LeftoverSource::SoftwareRegistryKey, ownership);
    }
}

/// Filesystem roots scanned for a targeted single-app or manual-name scan,
/// tagged with the corresponding [`LeftoverSource`].
pub fn targeted_discovery_roots(locations: &SystemLocations) -> Vec<(PathBuf, LeftoverSource)> {
    let mut roots = Vec::new();
    let mut seen = BTreeSet::new();
    let candidates = [
        (
            locations.program_files.clone(),
            LeftoverSource::InstallLocation,
        ),
        (
            locations.program_files_x86.clone(),
            LeftoverSource::InstallLocation,
        ),
        (
            locations
                .local_app_data
                .as_ref()
                .map(|dir| dir.join("Programs")),
            LeftoverSource::InstallLocation,
        ),
        (
            locations.program_data.clone(),
            LeftoverSource::ApplicationData,
        ),
        (
            locations.local_app_data.clone(),
            LeftoverSource::ApplicationData,
        ),
        (
            locations.roaming_app_data.clone(),
            LeftoverSource::ApplicationData,
        ),
    ];
    for (maybe_root, source) in candidates {
        let Some(root) = maybe_root else {
            continue;
        };
        let key = NormalizedPath::parse(&root)
            .map(|p| p.as_str().to_string())
            .unwrap_or_else(|_| root.to_string_lossy().to_lowercase());
        if seen.insert(key) {
            roots.push((root, source));
        }
    }
    roots
}

fn push_unique_ci(values: &mut Vec<String>, candidate: String) {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return;
    }
    if values
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(trimmed))
    {
        return;
    }
    values.push(trimmed.to_string());
}

fn add_product_name_variants(product_names: &mut Vec<String>, raw: &str) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    push_unique_ci(product_names, trimmed.to_string());
    if let Some(stripped) = strip_version_and_arch_suffix(trimmed) {
        let compact = compact_name(&stripped);
        if compact.chars().count() >= 4 && compact.chars().any(char::is_alphabetic) {
            push_unique_ci(product_names, stripped);
        }
    }
}

fn strip_version_and_arch_suffix(name: &str) -> Option<String> {
    let mut current = name.trim().to_string();
    loop {
        let trimmed = current.trim_end();
        let next = if let Some(open) = trimmed.rfind('(') {
            if trimmed.ends_with(')') {
                let inner = trimmed[open + 1..trimmed.len() - 1].trim().to_lowercase();
                if matches!(
                    inner.as_str(),
                    "x64" | "x86" | "64-bit" | "32-bit" | "arm64" | "win64" | "win32"
                ) {
                    Some(trimmed[..open].trim_end().to_string())
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        if let Some(updated) = next {
            current = updated;
            continue;
        }
        let mut parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() >= 2
            && let Some(last) = parts.last()
            && is_dotted_or_prefixed_version(last)
        {
            parts.pop();
            current = parts.join(" ");
            continue;
        }
        break;
    }
    let final_name = current.trim().to_string();
    (!final_name.is_empty() && !final_name.eq_ignore_ascii_case(name.trim())).then_some(final_name)
}

fn is_dotted_or_prefixed_version(token: &str) -> bool {
    let token = token.trim_matches(|ch: char| ch == '(' || ch == ')' || ch == '-');
    let without_v = token
        .strip_prefix('v')
        .or_else(|| token.strip_prefix('V'))
        .unwrap_or(token);
    let has_v_prefix = without_v.len() < token.len();
    let has_dot = without_v.contains('.');
    if !has_dot && !has_v_prefix {
        return false;
    }
    !without_v.is_empty()
        && without_v
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_digit())
        && without_v.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
}

fn leading_vendor_hint(name: &str) -> Option<String> {
    let mut parts = name.split_whitespace();
    let first = parts.next()?.trim_matches(|ch: char| !ch.is_alphanumeric());
    let _second = parts.next()?;
    let lower = first.to_lowercase();
    if first.chars().count() < 3
        || !first.chars().any(char::is_alphabetic)
        || is_generic_name_token(&lower)
        || is_global_scan_ignored_name(first)
    {
        return None;
    }
    Some(first.to_string())
}

fn add_publisher_vendor_names(vendor_names: &mut Vec<String>, publisher: &str) {
    let cleaned = clean_publisher_name(publisher);
    if cleaned.is_empty() {
        return;
    }
    if cleaned.chars().count() >= 3 && !is_generic_name_token(&cleaned.to_lowercase()) {
        push_unique_ci(vendor_names, cleaned.clone());
    }
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    if words.len() >= 2
        && let Some(first) = words.first()
        && first.chars().count() >= 3
        && first.chars().any(char::is_alphabetic)
        && !is_generic_name_token(&first.to_lowercase())
    {
        push_unique_ci(vendor_names, (*first).to_string());
    }
}

fn clean_publisher_name(publisher: &str) -> String {
    let mut words: Vec<String> = publisher
        .split(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ';' | '|'))
        .map(|part| part.trim_matches(|ch: char| ch == '.' || ch == '-'))
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect();
    while words.len() > 1 {
        let last = words
            .last()
            .map(|word| word.to_lowercase())
            .unwrap_or_default();
        if is_corporate_suffix(&last) {
            words.pop();
        } else {
            break;
        }
    }
    words.join(" ")
}

fn is_corporate_suffix(token: &str) -> bool {
    matches!(
        token,
        "inc"
            | "incorporated"
            | "corp"
            | "corporation"
            | "co"
            | "company"
            | "ltd"
            | "limited"
            | "llc"
            | "llp"
            | "gmbh"
            | "plc"
            | "ag"
            | "sa"
            | "sas"
            | "srl"
            | "sro"
            | "bv"
            | "nv"
            | "pty"
            | "kk"
            | "ab"
            | "oy"
            | "computer"
            | "computers"
            | "technologies"
            | "technology"
            | "tech"
            | "software"
            | "systems"
            | "electronics"
            | "electronic"
            | "semiconductor"
            | "international"
            | "group"
            | "holdings"
            | "foundation"
            | "labs"
            | "lab"
            | "studio"
            | "studios"
            | "interactive"
            | "entertainment"
            | "digital"
            | "memory"
            | "solutions"
            | "networks"
    )
}

fn is_generic_runner_executable(program: &str) -> bool {
    let file_name = program.rsplit(['\\', '/']).next().unwrap_or(program);
    let stem = file_name
        .strip_suffix(".exe")
        .or_else(|| file_name.strip_suffix(".EXE"))
        .unwrap_or(file_name)
        .to_lowercase();
    matches!(
        stem.as_str(),
        "msiexec"
            | "rundll32"
            | "cmd"
            | "powershell"
            | "pwsh"
            | "explorer"
            | "wscript"
            | "cscript"
            | "regsvr32"
            | "schtasks"
            | "sc"
    )
}

fn infer_install_dir_from_file(file: &Path, locations: &SystemLocations) -> Option<PathBuf> {
    let mut dir = file.parent()?.to_path_buf();
    let normalized = NormalizedPath::parse(&dir).ok()?;
    if !is_allowed_install_descendant(&dir, &normalized, locations) {
        return None;
    }
    if let Some(leaf) = dir.file_name().and_then(|name| name.to_str())
        && matches!(
            leaf.to_lowercase().as_str(),
            "bin" | "uninstall" | "uninst" | "setup" | "installer"
        )
        && let Some(parent) = dir.parent()
        && let Ok(parent_norm) = NormalizedPath::parse(parent)
        && is_allowed_install_descendant(parent, &parent_norm, locations)
    {
        dir = parent.to_path_buf();
    }
    Some(dir)
}

fn is_allowed_install_descendant(
    dir: &Path,
    path: &NormalizedPath,
    locations: &SystemLocations,
) -> bool {
    if protected_filesystem_reason(path, LeftoverSource::InstallLocation, locations).is_some() {
        return false;
    }
    let Some(relative) = relative_components_under_install_roots(dir, path, locations) else {
        return false;
    };
    let Some(first) = relative.first() else {
        return false;
    };
    !is_excluded_derived_install_container(first)
}

fn is_excluded_derived_install_container(first_component: &str) -> bool {
    matches!(
        first_component.to_lowercase().as_str(),
        "common files"
            | "installshield installation information"
            | "package cache"
            | "windowsapps"
            | "modifiablewindowsapps"
            | "windows"
            | "windows nt"
            | "windows defender"
            | "microsoft"
            | "unis"
            | "temp"
            | "tmp"
    )
}

fn relative_components_under_install_roots(
    dir: &Path,
    path: &NormalizedPath,
    locations: &SystemLocations,
) -> Option<Vec<String>> {
    let install_roots = [
        locations.program_files.clone(),
        locations.program_files_x86.clone(),
        locations
            .local_app_data
            .as_ref()
            .map(|dir| dir.join("Programs")),
    ];
    for root in install_roots.into_iter().flatten() {
        let Ok(root_norm) = NormalizedPath::parse(&root) else {
            continue;
        };
        if !root_norm.is_strict_ancestor_of(path) {
            continue;
        }
        let prefix = format!("{}\\", root_norm.as_str().trim_end_matches('\\'));
        if let Some(rest) = path.as_str().strip_prefix(&prefix) {
            let count = rest.split('\\').filter(|part| !part.is_empty()).count();
            if count == 0 {
                continue;
            }
            let normal_parts: Vec<String> = dir
                .components()
                .filter_map(|component| match component {
                    std::path::Component::Normal(part) => part.to_str().map(str::to_string),
                    _ => None,
                })
                .collect();
            if normal_parts.len() >= count {
                return Some(normal_parts[normal_parts.len() - count..].to_vec());
            }
            return Some(
                rest.split('\\')
                    .filter(|part| !part.is_empty())
                    .map(str::to_string)
                    .collect(),
            );
        }
    }
    None
}

fn extract_clues_from_install_dir(
    dir: &Path,
    locations: &SystemLocations,
    identity: &mut AppScanIdentity,
    record_derived_root: bool,
) {
    let Ok(normalized) = NormalizedPath::parse(dir) else {
        return;
    };
    if normalized.is_filesystem_root()
        || protected_filesystem_reason(&normalized, LeftoverSource::InstallLocation, locations)
            .is_some()
    {
        return;
    }
    if record_derived_root
        && is_allowed_install_descendant(dir, &normalized, locations)
        && !identity.derived_install_roots.iter().any(|existing| {
            NormalizedPath::parse(existing).is_ok_and(|existing_norm| existing_norm == normalized)
        })
    {
        identity.derived_install_roots.push(dir.to_path_buf());
    }

    if let Some(rel) = relative_components_under_install_roots(dir, &normalized, locations) {
        if rel.len() == 1 {
            if is_guessable_folder_name(&rel[0]) && !is_global_scan_ignored_name(&rel[0]) {
                add_product_name_variants(&mut identity.product_names, &rel[0]);
            }
        } else if rel.len() >= 2 {
            if is_guessable_folder_name(&rel[0]) && !is_excluded_derived_install_container(&rel[0])
            {
                push_unique_ci(&mut identity.vendor_names, rel[0].clone());
            }
            if is_guessable_folder_name(&rel[1]) && !is_global_scan_ignored_name(&rel[1]) {
                add_product_name_variants(&mut identity.product_names, &rel[1]);
            }
        }
        return;
    }

    if let Some(leaf) = dir.file_name().and_then(|name| name.to_str())
        && is_guessable_folder_name(leaf)
        && !is_global_scan_ignored_name(leaf)
    {
        add_product_name_variants(&mut identity.product_names, leaf);
    }
}

fn raw_alnum_tokens(value: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut prev_is_digit: Option<bool> = None;

    for ch in value.chars() {
        if ch.is_alphanumeric() {
            let is_digit = ch.is_ascii_digit();
            if let Some(prev) = prev_is_digit
                && prev != is_digit
                && !current.is_empty()
            {
                tokens.push(std::mem::take(&mut current));
            }
            for lower in ch.to_lowercase() {
                current.push(lower);
            }
            prev_is_digit = Some(is_digit);
        } else {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            prev_is_digit = None;
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn canonical_tokens(value: &str) -> Vec<String> {
    let mut tokens = raw_alnum_tokens(value);
    let len = tokens.len();
    if len >= 2
        && !tokens[len - 2].chars().all(|ch| ch.is_ascii_digit())
        && let Some(arabic) = roman_to_arabic(&tokens[len - 1])
    {
        tokens[len - 1] = arabic.to_string();
    }
    tokens
}

fn roman_to_arabic(token: &str) -> Option<&'static str> {
    match token {
        "i" => Some("1"),
        "ii" => Some("2"),
        "iii" => Some("3"),
        "iv" => Some("4"),
        "v" => Some("5"),
        "vi" => Some("6"),
        "vii" => Some("7"),
        "viii" => Some("8"),
        "ix" => Some("9"),
        "x" => Some("10"),
        _ => None,
    }
}

fn arabic_to_roman(token: &str) -> Option<&'static str> {
    match token {
        "1" => Some("i"),
        "2" => Some("ii"),
        "3" => Some("iii"),
        "4" => Some("iv"),
        "5" => Some("v"),
        "6" => Some("vi"),
        "7" => Some("vii"),
        "8" => Some("viii"),
        "9" => Some("ix"),
        "10" => Some("x"),
        _ => None,
    }
}

fn numeral_swapped_variants(name: &str) -> Vec<String> {
    let tokens = raw_alnum_tokens(name);
    if tokens.len() < 2 {
        return Vec::new();
    }
    let last = &tokens[tokens.len() - 1];
    if tokens[tokens.len() - 2]
        .chars()
        .all(|ch| ch.is_ascii_digit())
    {
        return Vec::new();
    }
    let swapped = roman_to_arabic(last).or_else(|| arabic_to_roman(last));
    let Some(swapped) = swapped else {
        return Vec::new();
    };
    let mut variant = tokens[..tokens.len() - 1].to_vec();
    variant.push(swapped.to_string());
    vec![variant.join(" ")]
}

fn matches_canonical_product(
    cand_tokens: &[String],
    cand_compact: &str,
    prod_tokens: &[String],
) -> bool {
    if prod_tokens.is_empty() {
        return false;
    }
    let prod_compact: String = prod_tokens.concat();
    if prod_compact.chars().count() < 3 || !prod_compact.chars().any(char::is_alphabetic) {
        return false;
    }
    if prod_tokens.len() == 1 && is_generic_name_token(&prod_tokens[0]) {
        return false;
    }
    if cand_compact == prod_compact {
        return true;
    }
    if prod_compact.chars().count() >= 4
        && (prod_tokens.len() >= 2 || !is_generic_name_token(&prod_tokens[0]))
        && cand_tokens.len() >= prod_tokens.len()
        && cand_tokens
            .windows(prod_tokens.len())
            .any(|window| window == prod_tokens)
    {
        return true;
    }
    false
}

fn matches_vendor_scoped_product(
    cand_tokens: &[String],
    cand_compact: &str,
    short_prod_tokens: &[String],
) -> bool {
    if short_prod_tokens.is_empty() {
        return false;
    }
    let short_compact: String = short_prod_tokens.concat();
    if short_compact.chars().count() < 4 || !has_distinctive_base_token(short_prod_tokens) {
        return false;
    }
    matches_canonical_product(cand_tokens, cand_compact, short_prod_tokens)
}

fn strip_trailing_numeral_token(tokens: &[String]) -> Option<&[String]> {
    if tokens.len() < 2 {
        return None;
    }
    let last = tokens.last()?;
    if last.chars().all(|ch| ch.is_ascii_digit()) {
        Some(&tokens[..tokens.len() - 1])
    } else {
        None
    }
}

fn has_distinctive_base_token(tokens: &[String]) -> bool {
    tokens.iter().any(|token| {
        token.chars().count() >= 3
            && token.chars().any(char::is_alphabetic)
            && !is_generic_name_token(token)
    })
}

fn is_system_only_container(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.starts_with('$')
        || trimmed.starts_with('.')
        || trimmed
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("s-1-"))
        || is_guid_like(trimmed)
    {
        return true;
    }
    let compact = compact_name(trimmed);
    matches!(
        compact.as_str(),
        "commonfiles"
            | "windowsapps"
            | "modifiablewindowsapps"
            | "windows"
            | "windowsnt"
            | "windowsdefender"
            | "system"
            | "system32"
            | "syswow64"
            | "temp"
            | "tmp"
            | "packagecache"
            | "packages"
            | "unis"
            | "programdata"
            | "programfiles"
            | "programfilesx86"
            | "appdata"
            | "local"
            | "roaming"
            | "wow6432node"
            | "installshieldinstallationinformation"
    )
}

/// Add registry keys and startup values found by read-only discovery to a plan.
pub fn extend_plan_with_discovered_registry(
    plan: &mut SnapshotPlan,
    candidates: &[RegistryScanCandidate],
    ownership: OwnershipEvidence,
) {
    let result =
        extend_plan_with_discovered_registry_checked(plan, candidates, ownership, |_, _| {
            Ok::<(), Infallible>(())
        });
    match result {
        Ok(()) => {}
        Err(never) => match never {},
    }
}

/// Add discovered registry candidates while periodically yielding control to
/// the caller for progress and cancellation checks.
pub fn extend_plan_with_discovered_registry_checked<E>(
    plan: &mut SnapshotPlan,
    candidates: &[RegistryScanCandidate],
    ownership: OwnershipEvidence,
    mut checkpoint: impl FnMut(usize, usize) -> Result<(), E>,
) -> Result<(), E> {
    const CHECKPOINT_CANDIDATES: usize = 128;
    let total = candidates.len();
    let mut builder = PlanBuilder::new(plan);
    for (index, candidate) in candidates.iter().enumerate() {
        if index % CHECKPOINT_CANDIDATES == 0 {
            checkpoint(index, total)?;
        }
        let Some(normalized) = candidate.key.normalized_path() else {
            continue;
        };
        if let Some(value_name) = &candidate.value_name {
            if !value_name.trim().is_empty() && is_startup_run_key(&normalized) {
                builder.add_registry_value_root(
                    candidate.key.clone(),
                    value_name.clone(),
                    LeftoverSource::StartupEntry,
                    ownership,
                );
            }
            continue;
        }
        if normalized.split('\\').count() < 2 || is_protected_registry_path(&normalized) {
            continue;
        }
        let source = if is_service_key(&candidate.key, &normalized) {
            LeftoverSource::Service
        } else if is_com_key(&normalized) {
            LeftoverSource::ComRegistryKey
        } else if is_uninstall_key(&normalized) {
            LeftoverSource::UninstallRegistryKey
        } else if is_app_software_key(&normalized) {
            LeftoverSource::SoftwareRegistryKey
        } else if is_classes_key(&normalized) {
            LeftoverSource::FileAssociation
        } else {
            continue;
        };
        builder.add_registry_root(candidate.key.clone(), source, ownership);
    }
    checkpoint(total, total)?;
    Ok(())
}

fn is_global_scan_ignored_name(name: &str) -> bool {
    if !is_guessable_folder_name(name) {
        return true;
    }
    let trimmed = name.trim();
    if trimmed.starts_with('$')
        || trimmed.starts_with('.')
        || trimmed
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("s-1-"))
        || is_guid_like(trimmed)
    {
        return true;
    }
    let compact = compact_name(trimmed);
    if compact.is_empty() {
        return true;
    }
    matches!(
        compact.as_str(),
        "commonfiles"
            | "windowsapps"
            | "modifiablewindowsapps"
            | "windowsnt"
            | "windowsdefender"
            | "windowsdefenderadvancedthreatprotection"
            | "windowsmail"
            | "windowsmediaplayer"
            | "windowsmultimediaplatform"
            | "windowsphotoviewer"
            | "windowsportabledevices"
            | "windowssecurity"
            | "windowssidebar"
            | "windowssync"
            | "windowspowershell"
            | "windowskits"
            | "windowsmessagingsubsystem"
            | "windowsholographic"
            | "windowsholographicdevices"
            | "windowsmasterstore"
            | "windowsupdate"
            | "referenceassemblies"
            | "msbuild"
            | "dotnet"
            | "internetexplorer"
            | "microsoft"
            | "microsoftoffice"
            | "microsoftnet"
            | "microsoftshared"
            | "msecache"
            | "xboxgames"
            | "applicationverifier"
            | "softwaredistribution"
            | "packagemanagement"
            | "packagecache"
            | "packages"
            | "programs"
            | "publishers"
            | "placeholdertilelogofolder"
            | "tiledatalayer"
            | "virtualstore"
            | "connecteddevicesplatform"
            | "comms"
            | "crashdumps"
            | "d3dscache"
            | "elevateddiagnostics"
            | "fontcache"
            | "iconcache"
            | "inetcache"
            | "inetcookies"
            | "applicationdata"
            | "history"
            | "temporaryinternetfiles"
            | "desktop"
            | "documents"
            | "downloads"
            | "favorites"
            | "links"
            | "music"
            | "pictures"
            | "savedgames"
            | "searches"
            | "videos"
            | "onedrive"
            | "usoprivate"
            | "usoshared"
            | "windows"
            | "temp"
            | "tmp"
            | "system"
            | "system32"
            | "syswow64"
            | "unis"
            | "programdata"
            | "programfiles"
            | "programfilesx86"
            | "appdata"
            | "local"
            | "roaming"
            | "wow6432node"
            | "cache"
            | "caches"
            | "log"
            | "logs"
            | "data"
            | "config"
            | "configs"
            | "bin"
            | "lib"
            | "libs"
            | "backup"
            | "backups"
            | "driver"
            | "drivers"
            | "font"
            | "fonts"
            | "icon"
            | "icons"
            | "asset"
            | "assets"
            | "resource"
            | "resources"
            | "dump"
            | "dumps"
            | "crash"
            | "crashes"
            | "report"
            | "reports"
            | "diagnostics"
            | "telemetry"
            | "state"
            | "storage"
            | "store"
            | "session"
            | "sessions"
            | "cert"
            | "certs"
            | "certificates"
            | "plugin"
            | "plugins"
            | "extension"
            | "extensions"
            | "theme"
            | "themes"
            | "locale"
            | "locales"
            | "lang"
            | "languages"
            | "module"
            | "modules"
            | "runtime"
            | "runtimes"
            | "sdk"
            | "sdks"
            | "shared"
            | "profile"
            | "profiles"
            | "db"
            | "database"
            | "databases"
            | "updates"
            | "installers"
            | "script"
            | "scripts"
            | "doc"
            | "docs"
            | "help"
            | "auth"
            | "token"
            | "tokens"
            | "keys"
            | "ssl"
            | "proxy"
            | "sync"
            | "index"
            | "search"
            | "debug"
            | "release"
            | "build"
            | "dist"
            | "out"
            | "src"
            | "include"
            | "share"
            | "var"
            | "etc"
            | "opt"
            | "ceip"
            | "sqmapi"
            | "assembly"
            | "assemblies"
            | "nativeimages"
            | "gac"
            | "feedback"
            | "staging"
            | "exports"
            | "imports"
            | "snapshots"
            | "workspace"
            | "workspaces"
    ) || is_generic_name_token(&compact)
}

fn is_guid_like(name: &str) -> bool {
    let trimmed = name.trim();
    let core = trimmed
        .strip_prefix('{')
        .and_then(|value| value.strip_suffix('}'))
        .unwrap_or(trimmed);
    core.len() == 36
        && core.chars().enumerate().all(|(index, ch)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                ch == '-'
            } else {
                ch.is_ascii_hexdigit()
            }
        })
}

fn is_owned_by_installed_apps(name: &str, installed_tokens: &[HashSet<String>]) -> bool {
    let tokens = name_tokens(name);
    if tokens.is_empty() {
        return true;
    }
    installed_tokens
        .iter()
        .any(|owned| tokens.iter().all(|token| owned.contains(token)))
}

fn installed_app_tokens(app: &InstalledApp) -> HashSet<String> {
    let mut tokens = name_tokens(&app.name);
    if let Some(publisher) = &app.publisher {
        tokens.extend(name_tokens(publisher));
    }
    if let Some(location) = &app.install_location {
        for component in location.components() {
            if let std::path::Component::Normal(part) = component
                && let Some(part) = part.to_str()
            {
                tokens.extend(name_tokens(part));
            }
        }
    }
    if let AppSource::Registry { key, .. } = &app.source {
        tokens.extend(name_tokens(key));
    }
    tokens
}

fn name_tokens(value: &str) -> HashSet<String> {
    value
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(str::to_lowercase)
        .filter(|token| token.chars().count() >= 2 && !is_generic_name_token(token))
        .collect()
}

fn compact_name(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_generic_name_token(token: &str) -> bool {
    matches!(
        token,
        "app"
            | "apps"
            | "application"
            | "applications"
            | "program"
            | "programs"
            | "software"
            | "system"
            | "systems"
            | "windows"
            | "window"
            | "win"
            | "win32"
            | "win64"
            | "x86"
            | "x64"
            | "file"
            | "files"
            | "common"
            | "local"
            | "roaming"
            | "appdata"
            | "programdata"
            | "programfiles"
            | "users"
            | "user"
            | "public"
            | "default"
            | "desktop"
            | "documents"
            | "downloads"
            | "music"
            | "pictures"
            | "videos"
            | "the"
            | "and"
            | "for"
            | "with"
            | "of"
            | "from"
            | "inc"
            | "incorporated"
            | "corp"
            | "corporation"
            | "co"
            | "company"
            | "ltd"
            | "limited"
            | "llc"
            | "gmbh"
            | "plc"
            | "ag"
            | "sa"
            | "srl"
            | "bv"
            | "pty"
            | "technologies"
            | "technology"
            | "tech"
            | "labs"
            | "lab"
            | "studio"
            | "studios"
            | "group"
            | "holdings"
            | "international"
            | "global"
            | "solutions"
            | "services"
            | "service"
            | "products"
            | "product"
            | "enterprise"
            | "enterprises"
            | "ventures"
            | "partners"
            | "media"
            | "digital"
            | "interactive"
            | "entertainment"
            | "games"
            | "gaming"
            | "network"
            | "networks"
            | "publishing"
            | "publisher"
            | "works"
            | "productions"
            | "consulting"
            | "client"
            | "server"
            | "player"
            | "viewer"
            | "editor"
            | "manager"
            | "tool"
            | "tools"
            | "utility"
            | "utilities"
            | "suite"
            | "pro"
            | "professional"
            | "premium"
            | "ultimate"
            | "standard"
            | "edition"
            | "version"
            | "free"
            | "trial"
            | "beta"
            | "alpha"
            | "setup"
            | "installer"
            | "update"
            | "updater"
            | "portable"
            | "online"
            | "cloud"
            | "web"
            | "community"
            | "classic"
            | "plus"
            | "home"
            | "personal"
            | "business"
    )
}

fn add_name_match_install_roots(plan: &mut SnapshotPlan, name: &str, locations: &SystemLocations) {
    for base in [
        locations.program_files.as_ref(),
        locations.program_files_x86.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        add_path_root(
            plan,
            base.join(name),
            LeftoverSource::InstallLocation,
            OwnershipEvidence::NameMatch,
            locations,
        );
    }
    if let Some(base) = &locations.local_app_data {
        add_path_root(
            plan,
            base.join("Programs").join(name),
            LeftoverSource::InstallLocation,
            OwnershipEvidence::NameMatch,
            locations,
        );
    }
}

fn add_name_match_roots(plan: &mut SnapshotPlan, name: &str, locations: &SystemLocations) {
    if !is_guessable_folder_name(name) {
        return;
    }
    for base in [
        locations.local_app_data.as_ref(),
        locations.roaming_app_data.as_ref(),
        locations.program_data.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        let candidate = base.join(name.trim());
        add_path_root(
            plan,
            candidate,
            LeftoverSource::ApplicationData,
            OwnershipEvidence::NameMatch,
            locations,
        );
    }
}

fn add_name_match_shortcuts(plan: &mut SnapshotPlan, name: &str, locations: &SystemLocations) {
    let name = name.trim();
    if !is_guessable_folder_name(name) {
        return;
    }
    let file_name = format!("{name}.lnk");
    let mut directories = Vec::new();
    for root in [
        locations.start_menu.as_ref(),
        locations.common_start_menu.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        directories.push(root.to_path_buf());
        directories.push(root.join("Programs"));
    }
    for root in [
        locations.desktop.as_ref(),
        locations.public_desktop.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        directories.push(root.to_path_buf());
    }
    for directory in directories {
        add_path_root(
            plan,
            directory.join(&file_name),
            LeftoverSource::Shortcut,
            OwnershipEvidence::NameMatch,
            locations,
        );
    }
}

fn add_name_match_registry_roots(plan: &mut SnapshotPlan, name: &str) {
    let name = name.trim();
    if !is_guessable_folder_name(name) {
        return;
    }
    for (hive, view) in [
        (RegistryHive::CurrentUser, RegistryView::Registry64),
        (RegistryHive::LocalMachine, RegistryView::Registry64),
        (RegistryHive::LocalMachine, RegistryView::Registry32),
    ] {
        add_app_software_registry_root(plan, hive, view, name, OwnershipEvidence::NameMatch);
        add_uninstall_registry_root(plan, hive, view, name, OwnershipEvidence::NameMatch);
        add_name_match_startup_values(plan, hive, view, name);
        add_name_match_file_association(plan, hive, view, name);
    }
    add_registry_root(
        plan,
        RegistryKeyRef::new(
            RegistryHive::LocalMachine,
            RegistryView::Registry64,
            format!(r"SYSTEM\CurrentControlSet\Services\{name}"),
        ),
        LeftoverSource::Service,
        OwnershipEvidence::NameMatch,
    );
}

fn add_name_match_startup_values(
    plan: &mut SnapshotPlan,
    hive: RegistryHive,
    view: RegistryView,
    name: &str,
) {
    for key_name in ["Run", "RunOnce"] {
        add_registry_value_root(
            plan,
            RegistryKeyRef::new(
                hive,
                view,
                format!(r"Software\Microsoft\Windows\CurrentVersion\{key_name}"),
            ),
            name.to_string(),
            LeftoverSource::StartupEntry,
            OwnershipEvidence::NameMatch,
        );
    }
}

fn add_name_match_file_association(
    plan: &mut SnapshotPlan,
    hive: RegistryHive,
    view: RegistryView,
    name: &str,
) {
    let executable = if name.to_lowercase().ends_with(".exe") {
        name.to_string()
    } else {
        format!("{name}.exe")
    };
    add_registry_root(
        plan,
        RegistryKeyRef::new(
            hive,
            view,
            format!(r"Software\Classes\Applications\{executable}"),
        ),
        LeftoverSource::FileAssociation,
        OwnershipEvidence::NameMatch,
    );
}

fn add_name_match_scheduled_task(plan: &mut SnapshotPlan, name: &str, locations: &SystemLocations) {
    let name = name.trim();
    if !is_guessable_folder_name(name) {
        return;
    }
    let Some(windows) = locations.windows_dir.as_ref() else {
        return;
    };
    add_path_root(
        plan,
        windows.join("System32").join("Tasks").join(name),
        LeftoverSource::ScheduledTask,
        OwnershipEvidence::NameMatch,
        locations,
    );
}

fn add_app_software_registry_root(
    plan: &mut SnapshotPlan,
    hive: RegistryHive,
    view: RegistryView,
    key_name: &str,
    ownership: OwnershipEvidence,
) {
    if !is_guessable_folder_name(key_name) {
        return;
    }
    add_registry_root(
        plan,
        RegistryKeyRef::new(hive, view, format!(r"Software\{key_name}")),
        LeftoverSource::SoftwareRegistryKey,
        ownership,
    );
}

/// Combine snapshot observations and caller-supplied candidates into a report.
pub fn evaluate_leftover_snapshots(
    app: &InstalledApp,
    plan: &SnapshotPlan,
    locations: &SystemLocations,
    before: Option<&UninstallSnapshot>,
    after: &UninstallSnapshot,
    extra_candidates: &[LeftoverCandidate],
) -> LeftoverReport {
    evaluate_leftover_plan(
        &app.id,
        &app.name,
        plan,
        locations,
        before,
        after,
        extra_candidates,
    )
}

/// Combine snapshot observations and caller-supplied candidates into a report
/// for an arbitrary application identity.
pub fn evaluate_leftover_plan(
    app_id: &str,
    app_name: &str,
    plan: &SnapshotPlan,
    locations: &SystemLocations,
    before: Option<&UninstallSnapshot>,
    after: &UninstallSnapshot,
    extra_candidates: &[LeftoverCandidate],
) -> LeftoverReport {
    let mut candidates = Vec::new();

    for root in &plan.paths {
        let Some(entry) = after.files.get(&root.normalized_path) else {
            continue;
        };
        let prefix = format!("{}\\", root.normalized_path.as_str());
        let contains_reparse_point = after
            .files
            .range(root.normalized_path.descendant_lower_bound()..)
            .take_while(|(path, _)| path.as_str().starts_with(&prefix))
            .any(|(_, observed)| observed.reparse_point);
        candidates.push(LeftoverCandidate::filesystem(
            root.path.clone(),
            root.source,
            root.ownership,
            PathFacts {
                is_reparse_point: entry.reparse_point,
                contains_reparse_point,
            },
        ));
    }

    for root in &plan.registry {
        let Some(key_id) = root.key.key_id() else {
            continue;
        };
        if after
            .registry
            .get(&key_id)
            .is_some_and(RegistrySnapshotEntry::is_key)
        {
            candidates.push(LeftoverCandidate::registry_key(
                root.key.clone(),
                root.source,
                root.ownership,
            ));
        }
    }

    for root in &plan.registry_values {
        let Some(value_id) = root.key.value_id(&root.name) else {
            continue;
        };
        if matches!(
            after.registry.get(&value_id),
            Some(RegistrySnapshotEntry::Value { .. })
        ) {
            candidates.push(LeftoverCandidate::registry_value(
                root.key.clone(),
                root.name.clone(),
                root.source,
                root.ownership,
            ));
        }
    }

    candidates.extend(extra_candidates.iter().cloned());

    let mut seen = HashSet::new();
    let mut items: Vec<ClassifiedLeftover> = candidates
        .into_iter()
        .filter(|candidate| seen.insert(candidate.target.sort_key()))
        .map(|candidate| {
            let mut item = classify_leftover(candidate, locations);
            item.observed_size_bytes = observed_size_bytes(after, &item.candidate.target);
            item
        })
        .collect();
    items.sort_by_cached_key(|item| item.candidate.target.sort_key());

    LeftoverReport {
        app_id: app_id.to_string(),
        app_name: app_name.to_string(),
        items,
        diff: before.map(|before| diff_snapshots(before, after)),
    }
}

fn observed_size_bytes(snapshot: &UninstallSnapshot, target: &LeftoverTarget) -> Option<u64> {
    let LeftoverTarget::FileSystem(path) = target else {
        return None;
    };
    let normalized = NormalizedPath::parse(path).ok()?;
    let mut found = false;
    let mut size = 0_u64;
    if let Some(entry) = snapshot.files.get(&normalized) {
        found = true;
        size = size.saturating_add(entry.size);
    }
    let prefix = format!("{}\\", normalized.as_str());
    for (_, entry) in snapshot
        .files
        .range(normalized.descendant_lower_bound()..)
        .take_while(|(entry_path, _)| entry_path.as_str().starts_with(&prefix))
    {
        found = true;
        size = size.saturating_add(entry.size);
    }
    found.then_some(size)
}

struct Verdict {
    classification: LeftoverClass,
    reason: LeftoverReason,
}

fn safe(reason: LeftoverReason) -> Verdict {
    Verdict {
        classification: LeftoverClass::SafeToClean,
        reason,
    }
}

fn needs_review(reason: LeftoverReason) -> Verdict {
    Verdict {
        classification: LeftoverClass::NeedsReview,
        reason,
    }
}

fn protected(reason: LeftoverReason) -> Verdict {
    Verdict {
        classification: LeftoverClass::Protected,
        reason,
    }
}

fn weak_ownership_reason(ownership: OwnershipEvidence) -> LeftoverReason {
    match ownership {
        OwnershipEvidence::NameMatch => LeftoverReason::NameMatchRequiresReview,
        _ => LeftoverReason::OwnershipUnknown,
    }
}

fn classify_filesystem(
    candidate: &LeftoverCandidate,
    path: &Path,
    locations: &SystemLocations,
) -> Verdict {
    let Ok(normalized) = NormalizedPath::parse(path) else {
        return protected(LeftoverReason::InvalidPath);
    };
    let Some(facts) = candidate.path_facts else {
        return needs_review(LeftoverReason::PathNotObserved);
    };
    if facts.is_reparse_point {
        return protected(LeftoverReason::ReparsePoint);
    }
    if facts.contains_reparse_point {
        return protected(LeftoverReason::NestedReparsePoint);
    }
    if let Some(reason) = protected_filesystem_reason(&normalized, candidate.source, locations) {
        return protected(reason);
    }
    if candidate.ownership == OwnershipEvidence::UserConfirmed {
        return safe(LeftoverReason::UserConfirmed);
    }

    let strong = candidate.ownership.is_strong();
    match candidate.source {
        LeftoverSource::InstallLocation => {
            if strong {
                safe(LeftoverReason::RegisteredInstallLocation)
            } else {
                needs_review(weak_ownership_reason(candidate.ownership))
            }
        }
        LeftoverSource::ApplicationData => {
            if !is_application_root(&normalized, locations) {
                return needs_review(LeftoverReason::OutsideAllowedRoots);
            }
            if strong {
                safe(LeftoverReason::OwnedApplicationData)
            } else {
                needs_review(weak_ownership_reason(candidate.ownership))
            }
        }
        LeftoverSource::Shortcut => {
            if !is_shortcut_root(&normalized, locations) {
                return needs_review(LeftoverReason::OutsideAllowedRoots);
            }
            if !normalized.as_str().ends_with(".lnk") || normalized.file_name().is_none() {
                return needs_review(LeftoverReason::NotAShortcut);
            }
            if strong {
                safe(LeftoverReason::VerifiedShortcut)
            } else {
                needs_review(weak_ownership_reason(candidate.ownership))
            }
        }
        LeftoverSource::ScheduledTask => {
            if !is_scheduled_task_path(&normalized, locations) {
                return needs_review(LeftoverReason::OutsideAllowedRoots);
            }
            if strong {
                safe(LeftoverReason::OwnedScheduledTask)
            } else {
                needs_review(weak_ownership_reason(candidate.ownership))
            }
        }
        _ => needs_review(LeftoverReason::SourceTargetMismatch),
    }
}

fn classify_registry(
    candidate: &LeftoverCandidate,
    key: &RegistryKeyRef,
    value_name: Option<&str>,
    _locations: &SystemLocations,
) -> Verdict {
    let Some(normalized) = key.normalized_path() else {
        return protected(LeftoverReason::InvalidRegistryPath);
    };
    let protected_key = is_protected_registry_path(&normalized);
    let allowed_startup_value = value_name.is_some_and(|name| !name.trim().is_empty())
        && candidate.source == LeftoverSource::StartupEntry
        && is_startup_run_key(&normalized);
    if protected_key && !allowed_startup_value {
        return protected(LeftoverReason::ProtectedRegistryRoot);
    }
    if normalized.split('\\').count() < 2 {
        return protected(LeftoverReason::ProtectedRegistryRoot);
    }
    if candidate.ownership == OwnershipEvidence::UserConfirmed {
        return safe(LeftoverReason::UserConfirmed);
    }

    let strong = candidate.ownership.is_strong();
    let scope = match candidate.source {
        LeftoverSource::UninstallRegistryKey if value_name.is_none() => {
            is_uninstall_key(&normalized).then_some(LeftoverReason::RegisteredUninstallKey)
        }
        LeftoverSource::SoftwareRegistryKey if value_name.is_none() => {
            is_app_software_key(&normalized).then_some(LeftoverReason::OwnedSoftwareKey)
        }
        LeftoverSource::FileAssociation if value_name.is_none() => {
            is_classes_key(&normalized).then_some(LeftoverReason::VerifiedFileAssociation)
        }
        LeftoverSource::ComRegistryKey if value_name.is_none() => {
            is_com_key(&normalized).then_some(LeftoverReason::VerifiedComRegistration)
        }
        LeftoverSource::Service if value_name.is_none() => {
            is_service_key(key, &normalized).then_some(LeftoverReason::OwnedService)
        }
        LeftoverSource::StartupEntry if value_name.is_some() => {
            let name = value_name.unwrap_or_default();
            if name.trim().is_empty() {
                return needs_review(LeftoverReason::InvalidStartupValueName);
            }
            is_startup_run_key(&normalized).then_some(LeftoverReason::OwnedStartupEntry)
        }
        _ => None,
    };
    let Some(safe_reason) = scope else {
        return needs_review(LeftoverReason::RegistryScopeNotAllowed);
    };
    if strong {
        safe(safe_reason)
    } else {
        needs_review(weak_ownership_reason(candidate.ownership))
    }
}

fn protected_filesystem_reason(
    path: &NormalizedPath,
    source: LeftoverSource,
    locations: &SystemLocations,
) -> Option<LeftoverReason> {
    if path.is_filesystem_root() {
        return Some(LeftoverReason::ProtectedRoot);
    }

    if let Some(windows) = normalize_location(locations.windows_dir.as_deref())
        && windows.is_same_or_ancestor_of(path)
        && !(source == LeftoverSource::ScheduledTask && is_scheduled_task_path(path, locations))
    {
        return Some(LeftoverReason::ProtectedSystemDirectory);
    }

    for directory in [
        locations.user_profile.as_deref(),
        locations.documents.as_deref(),
        locations.desktop.as_deref(),
        locations.downloads.as_deref(),
        locations.public_desktop.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if normalize_location(Some(directory)).is_some_and(|root| root == *path) {
            return Some(LeftoverReason::ProtectedUserDirectory);
        }
    }

    for directory in [
        locations.program_files.as_deref(),
        locations.program_files_x86.as_deref(),
        locations.program_data.as_deref(),
        locations.local_app_data.as_deref(),
        locations.roaming_app_data.as_deref(),
        locations.start_menu.as_deref(),
        locations.common_start_menu.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if normalize_location(Some(directory)).is_some_and(|root| root == *path) {
            return Some(LeftoverReason::ProtectedRoot);
        }
    }

    if let Some(root) = locations
        .program_files
        .as_deref()
        .and_then(|base| join_relative(base, "Common Files"))
        && root == *path
    {
        return Some(LeftoverReason::ProtectedRoot);
    }
    if let Some(root) = locations
        .program_files_x86
        .as_deref()
        .and_then(|base| join_relative(base, "Common Files"))
        && root == *path
    {
        return Some(LeftoverReason::ProtectedRoot);
    }

    for (base, relative, reason) in [
        (
            locations.local_app_data.as_deref(),
            "Programs",
            LeftoverReason::ProtectedRoot,
        ),
        (
            locations.local_app_data.as_deref(),
            "Microsoft",
            LeftoverReason::ProtectedRoot,
        ),
        (
            locations.local_app_data.as_deref(),
            "Packages",
            LeftoverReason::ProtectedRoot,
        ),
        (
            locations.local_app_data.as_deref(),
            "unis",
            LeftoverReason::ProtectedApplicationData,
        ),
        (
            locations.roaming_app_data.as_deref(),
            "Microsoft",
            LeftoverReason::ProtectedRoot,
        ),
        (
            locations.roaming_app_data.as_deref(),
            "unis",
            LeftoverReason::ProtectedApplicationData,
        ),
        (
            locations.program_data.as_deref(),
            "Microsoft",
            LeftoverReason::ProtectedRoot,
        ),
        (
            locations.program_data.as_deref(),
            "Packages",
            LeftoverReason::ProtectedRoot,
        ),
    ] {
        if let Some(root) = base.and_then(|base| join_relative(base, relative)) {
            let is_match = if reason == LeftoverReason::ProtectedApplicationData {
                root.is_same_or_ancestor_of(path)
            } else {
                root == *path
            };
            if is_match {
                return Some(reason);
            }
        }
    }

    None
}

pub(crate) fn backup_target_protection_reason(
    target: &LeftoverTarget,
    locations: &SystemLocations,
) -> Option<LeftoverReason> {
    match target {
        LeftoverTarget::FileSystem(path) => {
            let normalized = NormalizedPath::parse(path).ok()?;
            let source = if is_scheduled_task_path(&normalized, locations) {
                LeftoverSource::ScheduledTask
            } else {
                LeftoverSource::InstallLocation
            };
            protected_filesystem_reason(&normalized, source, locations)
        }
        LeftoverTarget::RegistryKey(key) => {
            let normalized = key.normalized_path()?;
            (normalized.split('\\').count() < 2 || is_protected_registry_path(&normalized))
                .then_some(LeftoverReason::ProtectedRegistryRoot)
        }
        LeftoverTarget::RegistryValue { key, name } => {
            let normalized = key.normalized_path()?;
            let allowed_user_path = key.hive == RegistryHive::CurrentUser
                && normalized == "environment"
                && name.eq_ignore_ascii_case("path");
            if normalized.split('\\').count() < 2 && !allowed_user_path {
                return Some(LeftoverReason::ProtectedRegistryRoot);
            }
            let allowed_startup_value = !name.trim().is_empty() && is_startup_run_key(&normalized);
            (is_protected_registry_path(&normalized) && !allowed_startup_value)
                .then_some(LeftoverReason::ProtectedRegistryRoot)
        }
    }
}

fn is_application_root(path: &NormalizedPath, locations: &SystemLocations) -> bool {
    [
        locations.program_files.as_deref(),
        locations.program_files_x86.as_deref(),
        locations.program_data.as_deref(),
        locations.local_app_data.as_deref(),
        locations.roaming_app_data.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|root| {
        normalize_location(Some(root)).is_some_and(|root| root.is_same_or_ancestor_of(path))
    })
}

fn is_shortcut_root(path: &NormalizedPath, locations: &SystemLocations) -> bool {
    [
        locations.desktop.as_deref(),
        locations.public_desktop.as_deref(),
        locations.start_menu.as_deref(),
        locations.common_start_menu.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|root| {
        normalize_location(Some(root)).is_some_and(|root| root.is_same_or_ancestor_of(path))
    })
}

fn is_scheduled_task_path(path: &NormalizedPath, locations: &SystemLocations) -> bool {
    let Some(windows) = normalize_location(locations.windows_dir.as_deref()) else {
        return false;
    };
    let Some(tasks_root) = join_normalized(&windows, r"System32\Tasks") else {
        return false;
    };
    if !tasks_root.is_strict_ancestor_of(path) {
        return false;
    }
    let Some(relative) = path
        .as_str()
        .strip_prefix(&format!("{}\\", tasks_root.as_str()))
    else {
        return false;
    };
    !relative
        .split('\\')
        .next()
        .is_some_and(|first| first == "microsoft")
}

fn normalize_location(path: Option<&Path>) -> Option<NormalizedPath> {
    path.and_then(|path| NormalizedPath::parse(path).ok())
}

fn join_relative(base: &Path, relative: &str) -> Option<NormalizedPath> {
    join_normalized(&normalize_location(Some(base))?, relative)
}

fn join_normalized(base: &NormalizedPath, relative: &str) -> Option<NormalizedPath> {
    let base = base.as_str().trim_end_matches('\\');
    NormalizedPath::parse_str(&format!(r"{base}\{relative}")).ok()
}

fn is_protected_registry_path(path: &str) -> bool {
    matches!(
        path,
        "software"
            | "software\\microsoft"
            | "software\\microsoft\\windows"
            | "software\\microsoft\\windows\\currentversion"
            | "software\\microsoft\\windows\\currentversion\\uninstall"
            | "software\\microsoft\\windows\\currentversion\\run"
            | "software\\microsoft\\windows\\currentversion\\runonce"
            | "software\\classes"
            | "software\\classes\\clsid"
            | "software\\classes\\interface"
            | "software\\classes\\appid"
            | "software\\classes\\typelib"
            | "software\\classes\\applications"
            | "software\\wow6432node"
            | "software\\wow6432node\\microsoft"
            | "software\\wow6432node\\microsoft\\windows"
            | "software\\wow6432node\\microsoft\\windows\\currentversion"
            | "software\\wow6432node\\microsoft\\windows\\currentversion\\uninstall"
            | "software\\wow6432node\\microsoft\\windows\\currentversion\\run"
            | "software\\wow6432node\\microsoft\\windows\\currentversion\\runonce"
            | "software\\wow6432node\\classes"
            | "software\\wow6432node\\classes\\clsid"
            | "software\\wow6432node\\classes\\interface"
            | "software\\wow6432node\\classes\\appid"
            | "software\\wow6432node\\classes\\typelib"
            | "software\\wow6432node\\classes\\applications"
            | "system"
            | "system\\currentcontrolset"
            | "system\\currentcontrolset\\services"
            | "system\\currentcontrolset\\control"
    ) || is_protected_registry_subtree(path)
}

fn is_protected_registry_subtree(path: &str) -> bool {
    [
        "software\\policies",
        "software\\wow6432node\\policies",
        "software\\microsoft\\windows\\currentversion\\policies",
        "software\\wow6432node\\microsoft\\windows\\currentversion\\policies",
    ]
    .iter()
    .any(|prefix| path == *prefix || path.starts_with(&format!("{prefix}\\")))
}

fn is_uninstall_key(path: &str) -> bool {
    [
        "software\\microsoft\\windows\\currentversion\\uninstall\\",
        "software\\wow6432node\\microsoft\\windows\\currentversion\\uninstall\\",
    ]
    .iter()
    .any(|prefix| {
        path.strip_prefix(prefix)
            .is_some_and(|rest| !rest.is_empty())
    })
}

fn is_app_software_key(path: &str) -> bool {
    let Some(rest) = path
        .strip_prefix("software\\")
        .or_else(|| path.strip_prefix("software\\wow6432node\\"))
    else {
        return false;
    };
    !(rest.is_empty()
        || rest == "classes"
        || rest.starts_with("classes\\")
        || rest == "policies"
        || rest.starts_with("policies\\")
        || rest == "microsoft\\windows"
        || rest.starts_with("microsoft\\windows\\"))
}

fn is_classes_key(path: &str) -> bool {
    ["software\\classes\\", "software\\wow6432node\\classes\\"]
        .iter()
        .any(|prefix| {
            path.strip_prefix(prefix)
                .is_some_and(|rest| !rest.is_empty())
        })
}

fn is_com_key(path: &str) -> bool {
    ["software\\classes\\", "software\\wow6432node\\classes\\"]
        .iter()
        .any(|prefix| {
            path.strip_prefix(prefix).is_some_and(|rest| {
                ["clsid\\", "interface\\", "appid\\", "typelib\\"]
                    .iter()
                    .any(|kind| rest.strip_prefix(kind).is_some_and(|name| !name.is_empty()))
            })
        })
}

fn is_service_key(key: &RegistryKeyRef, path: &str) -> bool {
    key.hive == RegistryHive::LocalMachine
        && path
            .strip_prefix("system\\currentcontrolset\\services\\")
            .is_some_and(|name| !name.is_empty() && !name.contains('\\'))
}

fn is_startup_run_key(path: &str) -> bool {
    matches!(
        path,
        "software\\microsoft\\windows\\currentversion\\run"
            | "software\\microsoft\\windows\\currentversion\\runonce"
            | "software\\wow6432node\\microsoft\\windows\\currentversion\\run"
            | "software\\wow6432node\\microsoft\\windows\\currentversion\\runonce"
    )
}

fn add_uninstall_registry_root(
    plan: &mut SnapshotPlan,
    hive: RegistryHive,
    view: RegistryView,
    key_name: &str,
    ownership: OwnershipEvidence,
) {
    if key_name.is_empty() || key_name.contains(['\\', '/', '\0']) || matches!(key_name, "." | "..")
    {
        return;
    }
    add_registry_root(
        plan,
        RegistryKeyRef::new(hive, view, format!("{UNINSTALL_REGISTRY_PATH}\\{key_name}")),
        LeftoverSource::UninstallRegistryKey,
        ownership,
    );
}

struct PlanBuilder<'a> {
    plan: &'a mut SnapshotPlan,
    registry_ids: HashSet<String>,
    registry_value_ids: HashSet<String>,
    path_keys: BTreeSet<String>,
}

impl<'a> PlanBuilder<'a> {
    fn new(plan: &'a mut SnapshotPlan) -> Self {
        let registry_ids = plan
            .registry
            .iter()
            .filter_map(|root| root.key.key_id())
            .collect();
        let registry_value_ids = plan
            .registry_values
            .iter()
            .filter_map(|root| root.key.value_id(&root.name))
            .collect();
        let path_keys = plan
            .paths
            .iter()
            .map(|root| root.normalized_path.as_str().to_string())
            .collect();
        Self {
            plan,
            registry_ids,
            registry_value_ids,
            path_keys,
        }
    }

    fn add_registry_root(
        &mut self,
        key: RegistryKeyRef,
        source: LeftoverSource,
        ownership: OwnershipEvidence,
    ) {
        let Some(key_id) = key.key_id() else {
            return;
        };
        if !self.registry_ids.insert(key_id) {
            return;
        }
        self.plan.registry.push(RegistrySnapshotRoot {
            key,
            source,
            ownership,
        });
    }

    fn add_registry_value_root(
        &mut self,
        key: RegistryKeyRef,
        name: String,
        source: LeftoverSource,
        ownership: OwnershipEvidence,
    ) {
        if name.trim().is_empty() || name.contains('\0') {
            return;
        }
        let Some(value_id) = key.value_id(&name) else {
            return;
        };
        if !self.registry_value_ids.insert(value_id) {
            return;
        }
        self.plan.registry_values.push(RegistryValueSnapshotRoot {
            key,
            name,
            source,
            ownership,
        });
    }

    fn add_path_root(
        &mut self,
        path: PathBuf,
        source: LeftoverSource,
        ownership: OwnershipEvidence,
        locations: &SystemLocations,
    ) {
        let Ok(normalized) = NormalizedPath::parse(&path) else {
            return;
        };
        if normalized.is_filesystem_root()
            || protected_filesystem_reason(&normalized, source, locations).is_some()
        {
            return;
        }
        if self.path_conflicts(&normalized) {
            return;
        }
        self.path_keys.insert(normalized.as_str().to_string());
        self.plan.paths.push(PathSnapshotRoot {
            path,
            normalized_path: normalized,
            source,
            ownership,
        });
    }

    fn path_conflicts(&self, normalized: &NormalizedPath) -> bool {
        let key = normalized.as_str();
        if self.path_keys.contains(key) {
            return true;
        }
        let mut end = key.len();
        while let Some(index) = key[..end].rfind('\\') {
            if index == 0 {
                break;
            }
            if self.path_keys.contains(&key[..index]) {
                return true;
            }
            end = index;
        }
        let prefix = format!("{key}\\");
        self.path_keys
            .range(prefix.clone()..)
            .next()
            .is_some_and(|existing| existing.starts_with(&prefix))
    }
}

fn add_registry_root(
    plan: &mut SnapshotPlan,
    key: RegistryKeyRef,
    source: LeftoverSource,
    ownership: OwnershipEvidence,
) {
    let Some(key_id) = key.key_id() else {
        return;
    };
    if plan
        .registry
        .iter()
        .any(|root| root.key.key_id().as_deref() == Some(key_id.as_str()))
    {
        return;
    }
    plan.registry.push(RegistrySnapshotRoot {
        key,
        source,
        ownership,
    });
}

fn add_registry_value_root(
    plan: &mut SnapshotPlan,
    key: RegistryKeyRef,
    name: String,
    source: LeftoverSource,
    ownership: OwnershipEvidence,
) {
    if name.trim().is_empty() || name.contains('\0') || key.value_id(&name).is_none() {
        return;
    }
    let Some(key_id) = key.key_id() else {
        return;
    };
    if plan.registry_values.iter().any(|root| {
        root.key.key_id().as_deref() == Some(key_id.as_str())
            && root.name.eq_ignore_ascii_case(&name)
    }) {
        return;
    }
    plan.registry_values.push(RegistryValueSnapshotRoot {
        key,
        name,
        source,
        ownership,
    });
}

fn add_path_root(
    plan: &mut SnapshotPlan,
    path: PathBuf,
    source: LeftoverSource,
    ownership: OwnershipEvidence,
    locations: &SystemLocations,
) {
    let Ok(normalized) = NormalizedPath::parse(&path) else {
        return;
    };
    if normalized.is_filesystem_root()
        || protected_filesystem_reason(&normalized, source, locations).is_some()
    {
        return;
    }
    if plan.paths.iter().any(|root| {
        root.normalized_path == normalized
            || root.normalized_path.is_same_or_ancestor_of(&normalized)
            || normalized.is_same_or_ancestor_of(&root.normalized_path)
    }) {
        return;
    }
    plan.paths.push(PathSnapshotRoot {
        path,
        normalized_path: normalized,
        source,
        ownership,
    });
}

fn is_guessable_folder_name(name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() || name.contains(['\\', '/', '\0']) || matches!(name, "." | "..") {
        return false;
    }
    !matches!(
        name.to_lowercase().as_str(),
        "microsoft"
            | "windows"
            | "programs"
            | "packages"
            | "common files"
            | "unis"
            | "temp"
            | "system"
            | "system32"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{FilesystemKind, FilesystemSnapshotEntry, SnapshotTimestamp};

    fn locations() -> SystemLocations {
        SystemLocations {
            windows_dir: Some(PathBuf::from(r"C:\Windows")),
            program_files: Some(PathBuf::from(r"C:\Program Files")),
            program_files_x86: Some(PathBuf::from(r"C:\Program Files (x86)")),
            program_data: Some(PathBuf::from(r"C:\ProgramData")),
            local_app_data: Some(PathBuf::from(r"C:\Users\Contoso\AppData\Local")),
            roaming_app_data: Some(PathBuf::from(r"C:\Users\Contoso\AppData\Roaming")),
            user_profile: Some(PathBuf::from(r"C:\Users\Contoso")),
            documents: Some(PathBuf::from(r"C:\Users\Contoso\Documents")),
            desktop: Some(PathBuf::from(r"C:\Users\Contoso\Desktop")),
            downloads: Some(PathBuf::from(r"C:\Users\Contoso\Downloads")),
            public_desktop: Some(PathBuf::from(r"C:\Users\Public\Desktop")),
            start_menu: Some(PathBuf::from(
                r"C:\Users\Contoso\AppData\Roaming\Microsoft\Windows\Start Menu",
            )),
            common_start_menu: Some(PathBuf::from(
                r"C:\ProgramData\Microsoft\Windows\Start Menu",
            )),
        }
    }

    fn key(hive: RegistryHive, path: &str) -> RegistryKeyRef {
        RegistryKeyRef::new(hive, RegistryView::Registry64, path)
    }

    fn app(source: AppSource, install_location: Option<&str>, name: &str) -> InstalledApp {
        InstalledApp {
            id: "test:app".to_string(),
            name: name.to_string(),
            version: Some("1.0".to_string()),
            publisher: Some("Contoso".to_string()),
            install_location: install_location.map(PathBuf::from),
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source,
            install_scope: InstallScope::Machine,
            system_component: false,
            is_update: false,
        }
    }

    fn file_entry(path: &str, reparse_point: bool) -> FilesystemSnapshotEntry {
        FilesystemSnapshotEntry {
            path: PathBuf::from(path),
            normalized_path: NormalizedPath::parse_str(path).expect("valid path"),
            kind: FilesystemKind::Directory,
            size: 0,
            modified: Some(SnapshotTimestamp {
                seconds: 1,
                nanos: 0,
            }),
            reparse_point,
        }
    }

    #[test]
    fn classifies_install_location_and_application_data() {
        let locations = locations();
        let install = LeftoverCandidate::filesystem(
            r"C:\Program Files\Contoso\App",
            LeftoverSource::InstallLocation,
            OwnershipEvidence::RegisteredInstallLocation,
            PathFacts::default(),
        );
        assert_eq!(
            classify_leftover(install, &locations).classification,
            LeftoverClass::SafeToClean
        );

        let custom_install = LeftoverCandidate::filesystem(
            r"D:\Apps\Contoso",
            LeftoverSource::InstallLocation,
            OwnershipEvidence::RegisteredInstallLocation,
            PathFacts::default(),
        );
        assert_eq!(
            classify_leftover(custom_install, &locations).classification,
            LeftoverClass::SafeToClean
        );

        let owned_data = LeftoverCandidate::filesystem(
            r"C:\Users\Contoso\AppData\Local\Contoso",
            LeftoverSource::ApplicationData,
            OwnershipEvidence::VerifiedAssociation,
            PathFacts::default(),
        );
        assert_eq!(
            classify_leftover(owned_data, &locations).classification,
            LeftoverClass::SafeToClean
        );

        let guessed_data = LeftoverCandidate::filesystem(
            r"C:\Users\Contoso\AppData\Local\Contoso",
            LeftoverSource::ApplicationData,
            OwnershipEvidence::NameMatch,
            PathFacts::default(),
        );
        assert_eq!(
            classify_leftover(guessed_data, &locations).classification,
            LeftoverClass::NeedsReview
        );

        let outside_data = LeftoverCandidate::filesystem(
            r"D:\Portable\Contoso",
            LeftoverSource::ApplicationData,
            OwnershipEvidence::VerifiedAssociation,
            PathFacts::default(),
        );
        let verdict = classify_leftover(outside_data, &locations);
        assert_eq!(verdict.classification, LeftoverClass::NeedsReview);
        assert_eq!(verdict.reason, LeftoverReason::OutsideAllowedRoots);
    }

    #[test]
    fn refuses_protected_roots_system_and_user_directories() {
        let locations = locations();
        let cases = [
            r"C:\",
            r"C:\Windows",
            r"C:\Windows\System32\Contoso",
            r"C:\Program Files",
            r"C:\Program Files (x86)",
            r"C:\ProgramData",
            r"C:\Users\Contoso\AppData\Local",
            r"C:\Users\Contoso\AppData\Roaming",
            r"C:\Users\Contoso",
            r"C:\Users\Contoso\Documents",
            r"C:\Users\Contoso\Desktop",
            r"C:\Users\Contoso\Downloads",
            r"C:\Users\Contoso\AppData\Local\Programs",
            r"C:\Users\Contoso\AppData\Local\Microsoft",
            r"C:\Users\Contoso\AppData\Local\unis\backups",
            r"C:\ProgramData\Microsoft",
            r"C:\Program Files\Common Files",
            r"C:\Users\Contoso\AppData\Roaming\Microsoft\Windows\Start Menu",
        ];
        for path in cases {
            let candidate = LeftoverCandidate::filesystem(
                path,
                LeftoverSource::InstallLocation,
                OwnershipEvidence::RegisteredInstallLocation,
                PathFacts::default(),
            );
            let verdict = classify_leftover(candidate, &locations);
            assert_eq!(verdict.classification, LeftoverClass::Protected, "{path}");
        }
    }

    #[test]
    fn refuses_reparse_points_and_unobserved_paths() {
        let locations = locations();
        let link = LeftoverCandidate::filesystem(
            r"C:\Program Files\Contoso",
            LeftoverSource::InstallLocation,
            OwnershipEvidence::RegisteredInstallLocation,
            PathFacts {
                is_reparse_point: true,
                contains_reparse_point: false,
            },
        );
        assert_eq!(
            classify_leftover(link, &locations).classification,
            LeftoverClass::Protected
        );

        let nested = LeftoverCandidate::filesystem(
            r"C:\Program Files\Contoso",
            LeftoverSource::InstallLocation,
            OwnershipEvidence::RegisteredInstallLocation,
            PathFacts {
                is_reparse_point: false,
                contains_reparse_point: true,
            },
        );
        let verdict = classify_leftover(nested, &locations);
        assert_eq!(verdict.classification, LeftoverClass::Protected);
        assert_eq!(verdict.reason, LeftoverReason::NestedReparsePoint);

        let mut unobserved = LeftoverCandidate::filesystem(
            r"C:\Program Files\Contoso",
            LeftoverSource::InstallLocation,
            OwnershipEvidence::RegisteredInstallLocation,
            PathFacts::default(),
        );
        unobserved.path_facts = None;
        assert_eq!(
            classify_leftover(unobserved, &locations).classification,
            LeftoverClass::NeedsReview
        );
    }

    #[test]
    fn classifies_shortcuts_and_scheduled_tasks() {
        let locations = locations();
        let shortcut = LeftoverCandidate::filesystem(
            r"C:\Users\Contoso\Desktop\Contoso App.lnk",
            LeftoverSource::Shortcut,
            OwnershipEvidence::VerifiedAssociation,
            PathFacts::default(),
        );
        assert_eq!(
            classify_leftover(shortcut, &locations).classification,
            LeftoverClass::SafeToClean
        );

        let wrong_extension = LeftoverCandidate::filesystem(
            r"C:\Users\Contoso\Desktop\Contoso.exe",
            LeftoverSource::Shortcut,
            OwnershipEvidence::VerifiedAssociation,
            PathFacts::default(),
        );
        assert_eq!(
            classify_leftover(wrong_extension, &locations).reason,
            LeftoverReason::NotAShortcut
        );

        let task = LeftoverCandidate::filesystem(
            r"C:\Windows\System32\Tasks\Contoso\Update",
            LeftoverSource::ScheduledTask,
            OwnershipEvidence::VerifiedAssociation,
            PathFacts::default(),
        );
        assert_eq!(
            classify_leftover(task, &locations).classification,
            LeftoverClass::SafeToClean
        );

        let tasks_root = LeftoverCandidate::filesystem(
            r"C:\Windows\System32\Tasks",
            LeftoverSource::ScheduledTask,
            OwnershipEvidence::VerifiedAssociation,
            PathFacts::default(),
        );
        assert_eq!(
            classify_leftover(tasks_root, &locations).classification,
            LeftoverClass::Protected
        );

        let builtin_task = LeftoverCandidate::filesystem(
            r"C:\Windows\System32\Tasks\Microsoft\Windows\Update",
            LeftoverSource::ScheduledTask,
            OwnershipEvidence::VerifiedAssociation,
            PathFacts::default(),
        );
        assert_eq!(
            classify_leftover(builtin_task, &locations).classification,
            LeftoverClass::Protected
        );
    }

    #[test]
    fn classifies_registry_scopes_and_shared_roots() {
        let locations = locations();
        let uninstall = LeftoverCandidate::registry_key(
            key(
                RegistryHive::CurrentUser,
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso",
            ),
            LeftoverSource::UninstallRegistryKey,
            OwnershipEvidence::RegisteredUninstallEntry,
        );
        assert_eq!(
            classify_leftover(uninstall, &locations).classification,
            LeftoverClass::SafeToClean
        );

        let uninstall_root = LeftoverCandidate::registry_key(
            key(
                RegistryHive::CurrentUser,
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
            LeftoverSource::UninstallRegistryKey,
            OwnershipEvidence::RegisteredUninstallEntry,
        );
        assert_eq!(
            classify_leftover(uninstall_root, &locations).classification,
            LeftoverClass::Protected
        );

        let software = LeftoverCandidate::registry_key(
            key(RegistryHive::CurrentUser, r"Software\Contoso\App"),
            LeftoverSource::SoftwareRegistryKey,
            OwnershipEvidence::VerifiedAssociation,
        );
        assert_eq!(
            classify_leftover(software, &locations).reason,
            LeftoverReason::OwnedSoftwareKey
        );

        let association = LeftoverCandidate::registry_key(
            key(
                RegistryHive::CurrentUser,
                r"Software\Classes\Contoso.Document",
            ),
            LeftoverSource::FileAssociation,
            OwnershipEvidence::VerifiedAssociation,
        );
        assert_eq!(
            classify_leftover(association, &locations).classification,
            LeftoverClass::SafeToClean
        );

        let com = LeftoverCandidate::registry_key(
            key(
                RegistryHive::LocalMachine,
                r"Software\Classes\CLSID\{01234567-0000-0000-0000-000000000000}",
            ),
            LeftoverSource::ComRegistryKey,
            OwnershipEvidence::VerifiedAssociation,
        );
        assert_eq!(
            classify_leftover(com, &locations).reason,
            LeftoverReason::VerifiedComRegistration
        );

        let com_root = LeftoverCandidate::registry_key(
            key(RegistryHive::LocalMachine, r"Software\Classes\CLSID"),
            LeftoverSource::ComRegistryKey,
            OwnershipEvidence::UserConfirmed,
        );
        assert_eq!(
            classify_leftover(com_root, &locations).classification,
            LeftoverClass::Protected
        );

        let service = LeftoverCandidate::registry_key(
            key(
                RegistryHive::LocalMachine,
                r"SYSTEM\CurrentControlSet\Services\ContosoSvc",
            ),
            LeftoverSource::Service,
            OwnershipEvidence::VerifiedAssociation,
        );
        assert_eq!(
            classify_leftover(service, &locations).reason,
            LeftoverReason::OwnedService
        );

        let wrong_hive_service = LeftoverCandidate::registry_key(
            key(
                RegistryHive::CurrentUser,
                r"SYSTEM\CurrentControlSet\Services\ContosoSvc",
            ),
            LeftoverSource::Service,
            OwnershipEvidence::VerifiedAssociation,
        );
        assert_eq!(
            classify_leftover(wrong_hive_service, &locations).classification,
            LeftoverClass::NeedsReview
        );

        let run_key = key(
            RegistryHive::CurrentUser,
            r"Software\Microsoft\Windows\CurrentVersion\Run",
        );
        let startup = LeftoverCandidate::registry_value(
            run_key.clone(),
            "ContosoAgent",
            LeftoverSource::StartupEntry,
            OwnershipEvidence::VerifiedAssociation,
        );
        assert_eq!(
            classify_leftover(startup, &locations).reason,
            LeftoverReason::OwnedStartupEntry
        );

        let run_key_target = LeftoverCandidate::registry_key(
            run_key.clone(),
            LeftoverSource::StartupEntry,
            OwnershipEvidence::VerifiedAssociation,
        );
        assert_eq!(
            classify_leftover(run_key_target, &locations).classification,
            LeftoverClass::Protected
        );

        let empty_startup = LeftoverCandidate::registry_value(
            run_key,
            "",
            LeftoverSource::StartupEntry,
            OwnershipEvidence::VerifiedAssociation,
        );
        assert_eq!(
            classify_leftover(empty_startup, &locations).classification,
            LeftoverClass::Protected
        );

        let policy = LeftoverCandidate::registry_key(
            key(RegistryHive::LocalMachine, r"Software\Policies\Contoso"),
            LeftoverSource::SoftwareRegistryKey,
            OwnershipEvidence::UserConfirmed,
        );
        assert_eq!(
            classify_leftover(policy, &locations).classification,
            LeftoverClass::Protected
        );
    }

    #[test]
    fn user_confirmation_never_overrides_protected_boundaries() {
        let locations = locations();
        let system = LeftoverCandidate::filesystem(
            r"C:\Windows\Contoso",
            LeftoverSource::ApplicationData,
            OwnershipEvidence::UserConfirmed,
            PathFacts::default(),
        );
        assert_eq!(
            classify_leftover(system, &locations).classification,
            LeftoverClass::Protected
        );

        let custom = LeftoverCandidate::filesystem(
            r"D:\Custom\Contoso",
            LeftoverSource::ApplicationData,
            OwnershipEvidence::UserConfirmed,
            PathFacts::default(),
        );
        assert_eq!(
            classify_leftover(custom, &locations).classification,
            LeftoverClass::SafeToClean
        );

        let registry = LeftoverCandidate::registry_key(
            key(RegistryHive::CurrentUser, r"Software\Contoso\Custom"),
            LeftoverSource::SoftwareRegistryKey,
            OwnershipEvidence::UserConfirmed,
        );
        assert_eq!(
            classify_leftover(registry, &locations).classification,
            LeftoverClass::SafeToClean
        );

        let registry_root = LeftoverCandidate::registry_key(
            key(RegistryHive::CurrentUser, r"Software"),
            LeftoverSource::SoftwareRegistryKey,
            OwnershipEvidence::UserConfirmed,
        );
        assert_eq!(
            classify_leftover(registry_root, &locations).classification,
            LeftoverClass::Protected
        );
    }

    #[test]
    fn builds_snapshot_plan_with_deduplication_and_protected_root_filtering() {
        let locations = locations();
        let registry_app = app(
            AppSource::Registry {
                hive: RegistryHive::LocalMachine,
                view: RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            Some(r"C:\Users\Contoso\AppData\Local\Contoso"),
            "Contoso",
        );

        let plan = build_snapshot_plan(&registry_app, &locations);

        assert!(plan.paths.iter().any(|root| {
            root.source == LeftoverSource::InstallLocation
                && root.normalized_path.as_str() == r"c:\users\contoso\appdata\local\contoso"
        }));
        assert_eq!(
            plan.paths
                .iter()
                .filter(|root| root.normalized_path.as_str()
                    == r"c:\users\contoso\appdata\local\contoso")
                .count(),
            1
        );
        assert!(plan.registry.iter().any(|root| {
            root.source == LeftoverSource::UninstallRegistryKey
                && root.key.key_id().as_deref()
                    == Some(
                        "hklm:64:key:software\\microsoft\\windows\\currentversion\\uninstall\\contoso",
                    )
        }));
        assert!(plan.paths.iter().any(|root| {
            root.source == LeftoverSource::ScheduledTask
                && root.path.as_path() == Path::new(r"C:\Windows\System32\Tasks\Contoso")
        }));
        assert!(
            plan.registry_values
                .iter()
                .any(|root| root.source == LeftoverSource::StartupEntry && root.name == "Contoso")
        );

        let protected_install = app(
            AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            Some(r"C:\Windows\System32\Contoso"),
            "Microsoft",
        );
        let plan = build_snapshot_plan(&protected_install, &locations);
        assert!(plan.paths.is_empty());
    }

    #[test]
    fn msi_plan_checks_both_machine_registry_views() {
        let locations = locations();
        let product_code = "{ABCDEF01-2345-6789-ABCD-EF0123456789}";
        let machine = app(
            AppSource::Msi {
                product_code: product_code.to_string(),
            },
            None,
            "Contoso MSI",
        );
        let plan = build_snapshot_plan(&machine, &locations);
        let msi_roots: Vec<_> = plan
            .registry
            .iter()
            .filter(|root| {
                root.source == LeftoverSource::UninstallRegistryKey
                    && root.key.path.ends_with(product_code)
            })
            .collect();
        assert_eq!(msi_roots.len(), 2);
        assert!(
            msi_roots
                .iter()
                .any(|root| root.key.view == RegistryView::Registry64)
        );
        assert!(
            msi_roots
                .iter()
                .any(|root| root.key.view == RegistryView::Registry32)
        );

        let mut user = machine.clone();
        user.install_scope = InstallScope::CurrentUser;
        let plan = build_snapshot_plan(&user, &locations);
        let msi_roots: Vec<_> = plan
            .registry
            .iter()
            .filter(|root| {
                root.source == LeftoverSource::UninstallRegistryKey
                    && root.key.path.ends_with(product_code)
            })
            .collect();
        assert_eq!(msi_roots.len(), 1);
        assert_eq!(msi_roots[0].key.hive, RegistryHive::CurrentUser);
    }

    #[test]
    fn evaluates_snapshots_for_leftovers_and_nested_reparse_points() {
        let locations = locations();
        let registry_key = RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso",
        );
        let snapshot_app = app(
            AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            Some(r"C:\Program Files\Contoso"),
            "Contoso",
        );
        let plan = SnapshotPlan {
            paths: vec![
                PathSnapshotRoot::new(
                    r"C:\Program Files\Contoso",
                    LeftoverSource::InstallLocation,
                    OwnershipEvidence::RegisteredInstallLocation,
                )
                .expect("root"),
            ],
            registry: vec![RegistrySnapshotRoot {
                key: registry_key.clone(),
                source: LeftoverSource::UninstallRegistryKey,
                ownership: OwnershipEvidence::RegisteredUninstallEntry,
            }],
            registry_values: Vec::new(),
            capture_file_descendants: true,
            capture_registry_descendants: true,
        };

        let mut before = UninstallSnapshot::default();
        before.files.insert(
            NormalizedPath::parse_str(r"C:\Program Files\Contoso\app.exe").expect("path"),
            file_entry(r"C:\Program Files\Contoso\app.exe", false),
        );

        let mut after = UninstallSnapshot::default();
        for path in [
            r"C:\Program Files\Contoso",
            r"C:\Program Files\Contoso\link",
        ] {
            let entry = file_entry(path, path.ends_with("link"));
            after.files.insert(entry.normalized_path.clone(), entry);
        }
        let reg_entry = RegistrySnapshotEntry::key(
            registry_key.hive,
            registry_key.view,
            registry_key.path.clone(),
        );
        after
            .registry
            .insert(reg_entry.id().expect("id"), reg_entry);

        let report = evaluate_leftover_snapshots(
            &snapshot_app,
            &plan,
            &locations,
            Some(&before),
            &after,
            &[],
        );

        assert_eq!(report.items.len(), 2);
        assert_eq!(report.count(LeftoverClass::Protected), 1);
        assert_eq!(report.count(LeftoverClass::SafeToClean), 1);
        assert_eq!(report.diff.expect("diff").removed_files.len(), 1);
    }

    #[test]
    fn records_observed_size_for_filesystem_leftovers_only() {
        let locations = locations();
        let registry_key = RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso",
        );
        let snapshot_app = app(
            AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            Some(r"C:\Program Files\Contoso"),
            "Contoso",
        );
        let plan = SnapshotPlan {
            paths: vec![
                PathSnapshotRoot::new(
                    r"C:\Program Files\Contoso",
                    LeftoverSource::InstallLocation,
                    OwnershipEvidence::RegisteredInstallLocation,
                )
                .expect("root"),
            ],
            registry: vec![RegistrySnapshotRoot {
                key: registry_key.clone(),
                source: LeftoverSource::UninstallRegistryKey,
                ownership: OwnershipEvidence::RegisteredUninstallEntry,
            }],
            registry_values: Vec::new(),
            capture_file_descendants: true,
            capture_registry_descendants: true,
        };

        let mut after = UninstallSnapshot::default();
        after.files.insert(
            NormalizedPath::parse_str(r"C:\Program Files\Contoso").expect("path"),
            file_entry(r"C:\Program Files\Contoso", false),
        );
        for (path, size) in [
            (r"C:\Program Files\Contoso\app.exe", 100_u64),
            (r"C:\Program Files\Contoso\data\cache.bin", 250),
            (r"C:\Other\big.bin", 999),
        ] {
            let entry = FilesystemSnapshotEntry {
                path: PathBuf::from(path),
                normalized_path: NormalizedPath::parse_str(path).expect("path"),
                kind: FilesystemKind::File,
                size,
                modified: None,
                reparse_point: false,
            };
            after.files.insert(entry.normalized_path.clone(), entry);
        }
        let reg_entry = RegistrySnapshotEntry::key(
            registry_key.hive,
            registry_key.view,
            registry_key.path.clone(),
        );
        after
            .registry
            .insert(reg_entry.id().expect("id"), reg_entry);

        let report =
            evaluate_leftover_snapshots(&snapshot_app, &plan, &locations, None, &after, &[]);

        let filesystem_item = report
            .items
            .iter()
            .find(|item| matches!(item.candidate.target, LeftoverTarget::FileSystem(_)))
            .expect("filesystem leftover");
        assert_eq!(filesystem_item.observed_size_bytes, Some(350));
        let registry_item = report
            .items
            .iter()
            .find(|item| matches!(item.candidate.target, LeftoverTarget::RegistryKey(_)))
            .expect("registry leftover");
        assert_eq!(registry_item.observed_size_bytes, None);
    }

    #[test]
    fn prefix_ranges_ignore_sorting_siblings_when_evaluating_descendants() {
        let locations = locations();
        let snapshot_app = app(
            AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            Some(r"C:\Program Files\Contoso"),
            "Contoso",
        );
        let plan = SnapshotPlan {
            paths: vec![
                PathSnapshotRoot::new(
                    r"C:\Program Files\Contoso",
                    LeftoverSource::InstallLocation,
                    OwnershipEvidence::RegisteredInstallLocation,
                )
                .expect("root"),
            ],
            ..SnapshotPlan::default()
        };
        let mut after = UninstallSnapshot::default();
        for (path, kind, size, reparse_point) in [
            (
                r"C:\Program Files\Contoso",
                FilesystemKind::Directory,
                5_u64,
                false,
            ),
            (
                r"C:\Program Files\Contoso!",
                FilesystemKind::File,
                100,
                false,
            ),
            (
                r"C:\Program Files\Contoso\link",
                FilesystemKind::File,
                7,
                true,
            ),
        ] {
            let normalized_path = NormalizedPath::parse_str(path).expect("path");
            let entry = FilesystemSnapshotEntry {
                path: PathBuf::from(path),
                normalized_path: normalized_path.clone(),
                kind,
                size,
                modified: None,
                reparse_point,
            };
            after.files.insert(normalized_path, entry);
        }

        let report =
            evaluate_leftover_snapshots(&snapshot_app, &plan, &locations, None, &after, &[]);

        let item = report
            .items
            .iter()
            .find(|item| matches!(item.candidate.target, LeftoverTarget::FileSystem(_)))
            .expect("filesystem leftover");
        assert_eq!(item.classification, LeftoverClass::Protected);
        assert_eq!(item.reason, LeftoverReason::NestedReparsePoint);
        assert_eq!(item.observed_size_bytes, Some(12));
    }

    #[test]
    fn builds_name_and_registry_scan_plans_with_review_only_name_matches() {
        let locations = locations();
        let plan = build_name_scan_plan("Contoso", &locations);
        assert!(
            plan.registry
                .iter()
                .all(|root| root.ownership == OwnershipEvidence::NameMatch)
        );
        assert!(plan.registry.iter().any(|root| {
            root.source == LeftoverSource::SoftwareRegistryKey
                && root.key.hive == RegistryHive::CurrentUser
                && root.key.view == RegistryView::Registry64
                && root.key.path == r"Software\Contoso"
        }));
        assert!(plan.registry.iter().any(|root| {
            root.source == LeftoverSource::UninstallRegistryKey
                && root.key.hive == RegistryHive::LocalMachine
                && root.key.view == RegistryView::Registry32
                && root.key.path == r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso"
        }));
        assert!(plan.registry.iter().any(|root| {
            root.source == LeftoverSource::Service
                && root.key.path == r"SYSTEM\CurrentControlSet\Services\Contoso"
        }));
        assert!(plan.registry.iter().any(|root| {
            root.source == LeftoverSource::FileAssociation
                && root.key.path == r"Software\Classes\Applications\Contoso.exe"
        }));
        assert_eq!(plan.registry_values.len(), 6);
        assert!(plan.registry_values.iter().all(|root| {
            root.source == LeftoverSource::StartupEntry
                && root.name == "Contoso"
                && root.ownership == OwnershipEvidence::NameMatch
        }));
        assert!(
            plan.paths
                .iter()
                .any(|root| root.path.as_path() == Path::new(r"C:\Program Files\Contoso"))
        );
        assert!(plan.paths.iter().any(|root| {
            root.path.as_path() == Path::new(r"C:\Users\Contoso\AppData\Local\Programs\Contoso")
        }));
        assert!(plan.paths.iter().any(|root| {
            root.source == LeftoverSource::Shortcut
                && root.path.as_path()
                    == Path::new(
                        r"C:\Users\Contoso\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Contoso.lnk",
                    )
        }));
        assert!(plan.paths.iter().any(|root| {
            root.source == LeftoverSource::ScheduledTask
                && root.path.as_path() == Path::new(r"C:\Windows\System32\Tasks\Contoso")
        }));
        assert!(
            plan.paths
                .iter()
                .all(|root| root.ownership == OwnershipEvidence::NameMatch)
        );
        assert!(build_name_scan_plan("..", &locations).is_empty());
        assert!(build_name_scan_plan("Contoso/Sub", &locations).is_empty());
        assert!(build_name_scan_plan("Windows", &locations).is_empty());

        let registry_plan = build_registry_scan_plan(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            "Contoso",
            &locations,
        );
        assert!(registry_plan.registry.iter().any(|root| {
            root.key.path == r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso"
                && root.ownership == OwnershipEvidence::RegisteredUninstallEntry
        }));
        assert!(registry_plan.registry.iter().any(|root| {
            root.key.path == r"Software\Contoso"
                && root.source == LeftoverSource::SoftwareRegistryKey
                && root.ownership == OwnershipEvidence::NameMatch
        }));
        assert_eq!(registry_plan.registry_values.len(), 6);

        let mut after = UninstallSnapshot::default();
        after.files.insert(
            NormalizedPath::parse_str(r"C:\Program Files\Contoso").expect("path"),
            file_entry(r"C:\Program Files\Contoso", false),
        );
        let software_key = RegistrySnapshotEntry::key(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Contoso",
        );
        after
            .registry
            .insert(software_key.id().expect("id"), software_key);
        let report = evaluate_leftover_plan(
            "scan:contoso",
            "Contoso",
            &plan,
            &locations,
            None,
            &after,
            &[],
        );
        assert_eq!(report.app_id, "scan:contoso");
        assert_eq!(report.items.len(), 2);
        assert!(
            report
                .items
                .iter()
                .all(|item| item.classification == LeftoverClass::NeedsReview)
        );
        assert!(
            report
                .items
                .iter()
                .all(|item| item.reason == LeftoverReason::NameMatchRequiresReview)
        );
    }

    #[test]
    fn evaluates_startup_services_associations_and_scheduled_tasks_as_review() {
        let locations = locations();
        let plan = build_name_scan_plan("Contoso", &locations);
        let mut after = UninstallSnapshot::default();

        let task_path = r"C:\Windows\System32\Tasks\Contoso";
        after.files.insert(
            NormalizedPath::parse_str(task_path).expect("task path"),
            file_entry(task_path, false),
        );
        let service = RegistrySnapshotEntry::key(
            RegistryHive::LocalMachine,
            RegistryView::Registry64,
            r"SYSTEM\CurrentControlSet\Services\Contoso",
        );
        after
            .registry
            .insert(service.id().expect("service id"), service);
        let association = RegistrySnapshotEntry::key(
            RegistryHive::LocalMachine,
            RegistryView::Registry64,
            r"Software\Classes\Applications\Contoso.exe",
        );
        after
            .registry
            .insert(association.id().expect("association id"), association);
        let run_path = r"Software\Microsoft\Windows\CurrentVersion\Run";
        let run_key = RegistrySnapshotEntry::key(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            run_path,
        );
        after
            .registry
            .insert(run_key.id().expect("run key id"), run_key);
        let run_value = RegistrySnapshotEntry::value(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            run_path,
            "Contoso",
            1,
            vec![0, 0],
        );
        after
            .registry
            .insert(run_value.id().expect("run value id"), run_value);

        let report = evaluate_leftover_plan(
            "scan:contoso",
            "Contoso",
            &plan,
            &locations,
            None,
            &after,
            &[],
        );
        let item = |predicate: &dyn Fn(&LeftoverTarget) -> bool| {
            report
                .items
                .iter()
                .find(|item| predicate(&item.candidate.target))
                .expect("classified leftover")
        };
        let task = item(
            &|target| matches!(target, LeftoverTarget::FileSystem(path) if path == Path::new(task_path)),
        );
        assert_eq!(task.candidate.source, LeftoverSource::ScheduledTask);
        let service_item = item(
            &|target| matches!(target, LeftoverTarget::RegistryKey(key) if key.path.ends_with(r"\Services\Contoso")),
        );
        assert_eq!(service_item.candidate.source, LeftoverSource::Service);
        let association_item = item(
            &|target| matches!(target, LeftoverTarget::RegistryKey(key) if key.path.ends_with(r"\Contoso.exe")),
        );
        assert_eq!(
            association_item.candidate.source,
            LeftoverSource::FileAssociation
        );
        let startup = item(
            &|target| matches!(target, LeftoverTarget::RegistryValue { name, .. } if name == "Contoso"),
        );
        assert_eq!(startup.candidate.source, LeftoverSource::StartupEntry);
        assert!(
            [task, service_item, association_item, startup]
                .iter()
                .all(|item| item.classification == LeftoverClass::NeedsReview
                    && item.reason == LeftoverReason::NameMatchRequiresReview)
        );
    }

    #[test]
    fn extends_plan_from_discovery_candidates_with_source_mapping() {
        let mut plan = SnapshotPlan::default();
        let run_key = RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Microsoft\Windows\CurrentVersion\Run",
        );
        let candidates = vec![
            RegistryScanCandidate {
                key: RegistryKeyRef::new(
                    RegistryHive::LocalMachine,
                    RegistryView::Registry64,
                    r"SYSTEM\CurrentControlSet\Services\ContosoAgent",
                ),
                value_name: None,
            },
            RegistryScanCandidate {
                key: RegistryKeyRef::new(
                    RegistryHive::LocalMachine,
                    RegistryView::Registry64,
                    r"Software\Classes\CLSID\{01234567-0000-0000-0000-000000000000}",
                ),
                value_name: None,
            },
            RegistryScanCandidate {
                key: RegistryKeyRef::new(
                    RegistryHive::CurrentUser,
                    RegistryView::Registry64,
                    r"Software\Classes\Contoso.Document",
                ),
                value_name: None,
            },
            RegistryScanCandidate {
                key: run_key.clone(),
                value_name: Some("ContosoAgent".to_string()),
            },
            RegistryScanCandidate {
                key: RegistryKeyRef::new(
                    RegistryHive::LocalMachine,
                    RegistryView::Registry64,
                    r"Software\Classes\CLSID",
                ),
                value_name: None,
            },
            RegistryScanCandidate {
                key: RegistryKeyRef::new(
                    RegistryHive::CurrentUser,
                    RegistryView::Registry64,
                    r"Software\Contoso",
                ),
                value_name: Some("Ignored".to_string()),
            },
        ];

        extend_plan_with_discovered_registry(&mut plan, &candidates, OwnershipEvidence::NameMatch);

        assert_eq!(plan.registry.len(), 3);
        assert!(plan.registry.iter().any(|root| {
            root.source == LeftoverSource::Service && root.ownership == OwnershipEvidence::NameMatch
        }));
        assert!(plan.registry.iter().any(|root| {
            root.source == LeftoverSource::ComRegistryKey && root.key.path.contains(r"\CLSID\{")
        }));
        assert!(
            plan.registry
                .iter()
                .any(|root| root.source == LeftoverSource::FileAssociation)
        );
        assert_eq!(plan.registry_values.len(), 1);
        assert_eq!(plan.registry_values[0].name, "ContosoAgent");
        assert_eq!(plan.registry_values[0].source, LeftoverSource::StartupEntry);
    }

    #[test]
    fn checked_registry_extension_is_cancellable_and_deduplicates_large_batches() {
        let mut plan = SnapshotPlan::default();
        let candidates: Vec<RegistryScanCandidate> = (0..300)
            .map(|index| RegistryScanCandidate {
                key: RegistryKeyRef::new(
                    RegistryHive::LocalMachine,
                    RegistryView::Registry64,
                    format!(r"SYSTEM\CurrentControlSet\Services\OldApp{index}"),
                ),
                value_name: None,
            })
            .collect();
        let mut checkpoints = Vec::new();

        let result = extend_plan_with_discovered_registry_checked(
            &mut plan,
            &candidates,
            OwnershipEvidence::NameMatch,
            |processed, total| {
                assert_eq!(total, candidates.len());
                checkpoints.push(processed);
                if processed >= 128 {
                    Err("cancelled")
                } else {
                    Ok(())
                }
            },
        );

        assert_eq!(result, Err("cancelled"));
        assert_eq!(checkpoints, vec![0, 128]);
        assert_eq!(plan.registry.len(), 128);

        let mut deduplicated = SnapshotPlan::default();
        let mut repeated = Vec::new();
        for index in 0..5_000 {
            repeated.push(RegistryScanCandidate {
                key: RegistryKeyRef::new(
                    RegistryHive::LocalMachine,
                    RegistryView::Registry64,
                    format!(r"SYSTEM\CurrentControlSet\Services\OldApp{index}"),
                ),
                value_name: None,
            });
        }
        repeated.extend(repeated.clone());
        repeated.push(RegistryScanCandidate {
            key: RegistryKeyRef::new(
                RegistryHive::LocalMachine,
                RegistryView::Registry64,
                r"system\currentcontrolset\services\oldapp0",
            ),
            value_name: None,
        });
        extend_plan_with_discovered_registry(
            &mut deduplicated,
            &repeated,
            OwnershipEvidence::NameMatch,
        );

        assert_eq!(deduplicated.registry.len(), 5_000);
    }

    #[test]
    fn global_and_manual_scan_plans_only_probe_registry_roots() {
        let locations = locations();
        let global = build_global_scan_plan(&[], &["OldApp".to_string()], &locations);
        let manual = build_name_scan_plan("OldApp", &locations);
        let baseline = build_snapshot_plan(
            &app(
                AppSource::Registry {
                    hive: RegistryHive::LocalMachine,
                    view: RegistryView::Registry64,
                    key: "Contoso".to_string(),
                },
                Some(r"C:\Program Files\Contoso"),
                "Contoso",
            ),
            &locations,
        );

        assert!(!global.capture_registry_descendants);
        assert!(!manual.capture_registry_descendants);
        assert!(baseline.capture_registry_descendants);
    }

    #[test]
    fn search_terms_ignore_generic_names_and_include_candidate_paths() {
        let mut plan = SnapshotPlan::default();
        plan.paths.push(
            PathSnapshotRoot::new(
                r"C:\Program Files\OldApp",
                LeftoverSource::InstallLocation,
                OwnershipEvidence::NameMatch,
            )
            .expect("valid root"),
        );

        let terms = scan_search_terms(
            &[
                "OldApp".to_string(),
                "App".to_string(),
                "{12345678-1234-1234-1234-123456789ABC}".to_string(),
            ],
            &plan,
        );

        assert!(terms.contains(&"oldapp".to_string()));
        assert!(terms.contains(&r"c:\program files\oldapp".to_string()));
        assert!(!terms.contains(&"app".to_string()));
        assert!(!terms.iter().any(|term| term.contains("12345678")));

        let spaced = scan_search_terms(&["My App".to_string()], &SnapshotPlan::default());
        assert!(spaced.contains(&"my app".to_string()));
        assert!(spaced.contains(&"myapp".to_string()));
        assert!(!spaced.contains(&"my".to_string()));
    }

    #[test]
    fn global_scan_selects_orphans_excluding_installed_and_system_names() {
        let mut installed = app(
            AppSource::Registry {
                hive: RegistryHive::LocalMachine,
                view: RegistryView::Registry64,
                key: "Contoso Editor".to_string(),
            },
            Some(r"C:\Program Files\Contoso\Editor"),
            "Contoso Editor",
        );
        installed.publisher = Some("Contoso Labs".to_string());
        let mut other = app(
            AppSource::Msi {
                product_code: "{11111111-2222-3333-4444-555555555555}".to_string(),
            },
            None,
            "Fabrikam Reader",
        );
        other.publisher = Some("Fabrikam".to_string());
        let mut unicode = app(
            AppSource::Msi {
                product_code: "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}".to_string(),
            },
            None,
            "网易云音乐",
        );
        unicode.publisher = None;

        let discovered = vec![
            "Contoso".to_string(),
            "Contoso Editor".to_string(),
            "Fabrikam".to_string(),
            "网易云音乐".to_string(),
            "OldApp".to_string(),
            "oldapp".to_string(),
            "Common Files".to_string(),
            "WindowsApps".to_string(),
            "Microsoft".to_string(),
            "Package Cache".to_string(),
            "Temp".to_string(),
            "unis".to_string(),
            "$Recycle.Bin".to_string(),
            "S-1-5-21-1".to_string(),
            "{12345678-1234-1234-1234-123456789ABC}".to_string(),
            "OldApp".to_string(),
        ];

        let names = select_global_scan_names(&[installed, other, unicode], &discovered);

        assert_eq!(names, vec!["OldApp".to_string()]);
    }

    #[test]
    fn global_scan_plan_uses_name_matches_for_orphan_names_only() {
        let locations = locations();
        let installed = app(
            AppSource::Registry {
                hive: RegistryHive::LocalMachine,
                view: RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            Some(r"C:\Program Files\Contoso"),
            "Contoso",
        );
        let discovered = vec![
            "Contoso".to_string(),
            "OldApp".to_string(),
            "Common Files".to_string(),
        ];

        let plan = build_global_scan_plan(&[installed], &discovered, &locations);

        assert!(
            plan.paths
                .iter()
                .all(|root| root.ownership == OwnershipEvidence::NameMatch)
        );
        assert!(
            plan.registry
                .iter()
                .all(|root| root.ownership == OwnershipEvidence::NameMatch)
        );
        assert!(
            plan.paths
                .iter()
                .any(|root| root.path == Path::new(r"C:\Program Files\OldApp"))
        );
        assert!(plan.paths.iter().any(|root| {
            root.path == Path::new(r"C:\Users\Contoso\AppData\Local\Programs\OldApp")
        }));
        assert!(
            plan.paths
                .iter()
                .any(|root| root.path == Path::new(r"C:\Users\Contoso\AppData\Local\OldApp"))
        );
        assert!(
            plan.paths
                .iter()
                .any(|root| { root.path == Path::new(r"C:\Users\Contoso\AppData\Roaming\OldApp") })
        );
        assert!(
            plan.paths
                .iter()
                .any(|root| root.path == Path::new(r"C:\ProgramData\OldApp"))
        );
        assert!(plan.paths.iter().any(|root| {
            root.source == LeftoverSource::Shortcut && root.path.ends_with("OldApp.lnk")
        }));
        assert!(
            plan.registry
                .iter()
                .any(|root| root.key.path == r"Software\OldApp")
        );
        assert!(
            plan.paths
                .iter()
                .all(|root| !root.path.ends_with("Contoso"))
        );
        assert!(
            plan.registry
                .iter()
                .all(|root| !root.key.path.ends_with(r"\Contoso"))
        );
    }

    #[test]
    fn global_registry_terms_do_not_split_vendor_names_into_broad_tokens() {
        let locations = locations();
        let names = vec!["Microsoft SDKs".to_string(), "Contoso Editor".to_string()];
        let plan = build_global_scan_plan(&[], &names, &locations);

        let terms = scan_global_search_terms(&names);

        assert!(terms.iter().any(|term| term == "microsoft sdks"));
        assert!(terms.iter().any(|term| term == "contosoeditor"));
        assert!(
            terms
                .iter()
                .all(|term| !matches!(term.as_str(), "microsoft" | "sdks" | "contoso" | "editor")),
            "global scan must not search the registry for isolated vendor or product tokens: {terms:?}"
        );
        assert!(
            !plan.paths.is_empty()
                && terms
                    .iter()
                    .all(|term| !term.contains('\\') && !term.contains('/')),
            "global scan terms must stay name-derived instead of adding every planned path: {terms:?}"
        );

        let manual = scan_search_terms(&names, &plan);
        assert!(manual.iter().any(|term| term == "microsoft"));
        assert!(manual.iter().any(|term| term == "contoso"));
        assert!(
            plan.paths.iter().any(|root| {
                let path = root.normalized_path.as_str().trim_end_matches('\\');
                manual.iter().any(|term| term == path)
            }),
            "exact-name discovery keeps planned path terms"
        );
    }

    #[test]
    fn global_scan_roots_cover_install_and_app_data_locations() {
        let locations = locations();
        let roots = global_scan_roots(&locations);
        assert_eq!(
            roots,
            vec![
                PathBuf::from(r"C:\Program Files"),
                PathBuf::from(r"C:\Program Files (x86)"),
                PathBuf::from(r"C:\Users\Contoso\AppData\Local\Programs"),
                PathBuf::from(r"C:\Users\Contoso\AppData\Local"),
                PathBuf::from(r"C:\Users\Contoso\AppData\Roaming"),
                PathBuf::from(r"C:\ProgramData"),
            ]
        );
    }

    #[test]
    fn extracts_identity_clues_from_publisher_display_icon_and_uninstall_string() {
        let locations = locations();
        let app = InstalledApp {
            id: "registry:hklm:32:{CONTOSO-GUID}".to_string(),
            name: "XY Suite 3".to_string(),
            version: Some("3.03.36".to_string()),
            publisher: Some("ContosoTek Computer Inc.".to_string()),
            install_location: None,
            display_icon: Some(r#""C:\Program Files (x86)\Contoso\XY Suite III\Suite.exe",0"#.to_string()),
            uninstall_string: Some(
                r#""C:\Program Files (x86)\InstallShield Installation Information\{GUID}\setup.exe" /remove"#.to_string(),
            ),
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Registry {
                hive: RegistryHive::LocalMachine,
                view: RegistryView::Registry32,
                key: "{CONTOSO-GUID}".to_string(),
            },
            install_scope: InstallScope::Machine,
            system_component: false,
            is_update: false,
        };

        let identity = extract_app_scan_identity(&app, &locations);

        assert!(identity.product_names.iter().any(|n| n == "XY Suite 3"));
        assert!(identity.product_names.iter().any(|n| n == "XY Suite III"));
        assert!(identity.vendor_names.iter().any(|n| n == "ContosoTek"));
        assert!(identity.vendor_names.iter().any(|n| n == "Contoso"));
        assert_eq!(
            identity.derived_install_roots,
            vec![PathBuf::from(
                r"C:\Program Files (x86)\Contoso\XY Suite III"
            )]
        );
        assert!(
            identity
                .derived_install_roots
                .iter()
                .all(|dir| !dir.to_string_lossy().contains("InstallShield")),
            "InstallShield cache directories must never become derived install roots"
        );

        let plan = build_snapshot_plan(&app, &locations);
        assert!(plan.paths.iter().any(|root| {
            root.path == Path::new(r"C:\Program Files (x86)\Contoso\XY Suite III")
                && root.source == LeftoverSource::InstallLocation
                && root.ownership == OwnershipEvidence::NameMatch
        }));
    }

    #[test]
    fn normalizes_roman_numerals_and_prevents_short_or_generic_false_positives() {
        let identity = AppScanIdentity {
            product_names: vec!["XY Suite 3".to_string()],
            vendor_names: vec!["ContosoTek".to_string()],
            ..AppScanIdentity::default()
        };

        assert!(matches_vendor_name("Contoso", &identity));
        assert!(matches_vendor_name("ContosoTek", &identity));
        assert!(!matches_vendor_name("OtherVendor", &identity));
        assert!(!matches_vendor_name("Common Files", &identity));

        assert!(matches_product_name("XY Suite III", &identity, true));
        assert!(matches_product_name("XYSuite3", &identity, false));
        assert!(matches_product_name("XY-Suite-III", &identity, false));
        assert!(matches_product_name("XY Suite 3 Logs", &identity, true));

        assert!(!matches_product_name("XY", &identity, true));
        assert!(!matches_product_name("Suite", &identity, true));
        assert!(!matches_product_name("3", &identity, true));
        assert!(!matches_product_name("ALL", &identity, true));
        assert!(!matches_product_name("OtherTool", &identity, true));

        let terms = scan_search_terms_for_identity(&identity, &SnapshotPlan::default());
        assert!(terms.contains(&"xy suite 3".to_string()));
        assert!(terms.contains(&"xysuite3".to_string()));
        assert!(terms.contains(&"xy suite iii".to_string()));
        assert!(terms.contains(&"xysuiteiii".to_string()));
        assert!(
            terms
                .iter()
                .all(|t| !matches!(t.as_str(), "xy" | "suite" | "3" | "iii")),
            "short or generic single tokens must not leak into registry search terms: {terms:?}"
        );
    }

    #[test]
    fn vendor_scoped_matching_strips_vendor_prefix_without_matching_siblings() {
        let identity = AppScanIdentity {
            product_names: vec![
                "Contoso Canvas 2.5 (x64)".to_string(),
                "Contoso Canvas".to_string(),
            ],
            vendor_names: vec!["Contoso".to_string()],
            ..AppScanIdentity::default()
        };

        assert!(matches_product_name("Canvas", &identity, true));
        assert!(matches_product_name("Contoso Canvas", &identity, false));
        assert!(!matches_product_name("Canvas", &identity, false));
        assert!(!matches_product_name("Drive", &identity, true));

        let generic_suffix = AppScanIdentity {
            product_names: vec!["Contoso Studio".to_string()],
            vendor_names: vec!["Contoso".to_string()],
            ..AppScanIdentity::default()
        };
        assert!(
            !matches_product_name("Studio", &generic_suffix, true),
            "generic product suffix alone must not match even inside a vendor container"
        );
    }

    #[test]
    fn software_container_filtering_protects_system_keys_and_allows_microsoft_only_for_vendor() {
        let third_party = extract_name_scan_identity("Contoso Editor");
        assert!(is_software_container_ignored("Classes", &third_party));
        assert!(is_software_container_ignored("Policies", &third_party));
        assert!(is_software_container_ignored("WOW6432Node", &third_party));
        assert!(is_software_container_ignored("Microsoft", &third_party));
        assert!(!is_software_container_ignored("Contoso", &third_party));

        let ms_identity = AppScanIdentity {
            product_names: vec!["Contoso Tool".to_string()],
            vendor_names: vec!["Microsoft".to_string()],
            ..AppScanIdentity::default()
        };
        assert!(!is_software_container_ignored("Microsoft", &ms_identity));
        assert!(is_protected_microsoft_software_child("Windows"));
        assert!(is_protected_microsoft_software_child("Windows NT"));
        assert!(!is_protected_microsoft_software_child("Contoso Tool"));
    }

    #[test]
    fn global_scan_ignores_generic_folder_nouns_and_short_registry_terms() {
        let discovered = vec![
            "cache".to_string(),
            "Logs".to_string(),
            "data".to_string(),
            "bin".to_string(),
            "Tools".to_string(),
            "Foo".to_string(),
            "ContosoLegacy".to_string(),
        ];
        let selected = select_global_scan_names(&[], &discovered);
        assert!(selected.iter().any(|name| name == "ContosoLegacy"));
        for noisy in ["cache", "Logs", "data", "bin", "Tools"] {
            assert!(
                selected
                    .iter()
                    .all(|name| !name.eq_ignore_ascii_case(noisy)),
                "generic folder noun {noisy:?} must be excluded from global scan: {selected:?}"
            );
        }

        let terms = scan_global_search_terms(&selected);
        assert!(terms.contains(&"contosolegacy".to_string()));
        assert!(
            terms.iter().all(|term| term != "foo"),
            "3-character global terms must not trigger broad registry substring matches: {terms:?}"
        );
    }

    #[test]
    fn parses_utf8_and_utf16le_scheduled_task_xml_exec_commands() {
        let xml = r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2">
  <Actions Context="Author">
    <Exec>
      <Command>"%ProgramFiles%\Contoso\Updater &amp; Helper.exe"</Command>
      <Arguments>--popup &quot;daily&quot;</Arguments>
    </Exec>
  </Actions>
</Task>"#;
        let utf8_actions = extract_task_exec_commands(xml.as_bytes());
        assert_eq!(utf8_actions.len(), 1);
        assert_eq!(
            utf8_actions[0].command,
            r#""%ProgramFiles%\Contoso\Updater & Helper.exe""#
        );
        assert_eq!(
            utf8_actions[0].arguments.as_deref(),
            Some(r#"--popup "daily""#)
        );

        let mut utf16le = vec![0xFF, 0xFE];
        for unit in xml.encode_utf16() {
            utf16le.extend_from_slice(&unit.to_le_bytes());
        }
        let utf16_actions = extract_task_exec_commands(&utf16le);
        assert_eq!(utf16_actions, utf8_actions);

        let locations = locations();
        let anchor = NormalizedPath::parse(Path::new(r"C:\Program Files\Contoso")).expect("anchor");
        assert!(task_action_references_anchors(
            &utf16_actions[0],
            &[anchor],
            &locations
        ));
    }

    #[test]
    fn extends_plan_with_verified_shortcuts_and_tasks_while_skipping_microsoft_tasks() {
        let locations = locations();
        let app = app(
            AppSource::Registry {
                hive: RegistryHive::LocalMachine,
                view: RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            Some(r"C:\Program Files\Contoso"),
            "Contoso Editor",
        );
        let identity = extract_app_scan_identity(&app, &locations);
        let mut plan = build_snapshot_plan(&app, &locations);

        let shortcuts = vec![
            DiscoveredShortcut {
                shortcut_path: PathBuf::from(r"C:\Users\Contoso\Desktop\Launch.lnk"),
                target_path: Some(PathBuf::from(r"C:\Program Files\Contoso\editor.exe")),
                arguments: None,
            },
            DiscoveredShortcut {
                shortcut_path: PathBuf::from(r"C:\Users\Contoso\Desktop\Contoso Editor.lnk"),
                target_path: Some(PathBuf::from(r"D:\Other\launcher.exe")),
                arguments: None,
            },
        ];
        extend_plan_with_discovered_shortcuts(&mut plan, &shortcuts, &identity, true, &locations);

        let verified_shortcut = plan
            .paths
            .iter()
            .find(|root| root.path == Path::new(r"C:\Users\Contoso\Desktop\Launch.lnk"))
            .expect("verified shortcut");
        assert_eq!(
            verified_shortcut.ownership,
            OwnershipEvidence::VerifiedAssociation
        );

        let tasks = vec![
            DiscoveredScheduledTask {
                task_path: PathBuf::from(r"C:\Windows\System32\Tasks\ContosoCorp\AutoCheck"),
                relative_name: r"ContosoCorp\AutoCheck".to_string(),
                actions: vec![ParsedTaskAction {
                    command: r"C:\Program Files\Contoso\updater.exe".to_string(),
                    arguments: None,
                }],
            },
            DiscoveredScheduledTask {
                task_path: PathBuf::from(r"C:\Windows\System32\Tasks\Microsoft\Windows\Contoso"),
                relative_name: r"Microsoft\Windows\Contoso".to_string(),
                actions: vec![ParsedTaskAction {
                    command: r"C:\Program Files\Contoso\updater.exe".to_string(),
                    arguments: None,
                }],
            },
        ];
        extend_plan_with_discovered_tasks(&mut plan, &tasks, &identity, true, &locations);

        let verified_task = plan
            .paths
            .iter()
            .find(|root| root.path == Path::new(r"C:\Windows\System32\Tasks\ContosoCorp\AutoCheck"))
            .expect("verified task");
        assert_eq!(
            verified_task.ownership,
            OwnershipEvidence::VerifiedAssociation
        );
        assert!(!plan.paths.iter().any(|root| {
            root.source == LeftoverSource::ScheduledTask
                && root.path.to_string_lossy().contains(r"\Microsoft\")
        }));
    }

    #[test]
    fn observation_identity_and_plan_refuse_system_hosts_and_keep_candidates_needs_review() {
        let locations = locations();
        let shortcut = crate::owner::OwnerObservation::shortcut(
            crate::owner::ShortcutInfo {
                shortcut_path: PathBuf::from(r"C:\Users\Contoso\Desktop\PopWidget.lnk"),
                target_path: Some(PathBuf::from(
                    r"C:\Program Files\AcmeCorp\PopWidget\pop.exe",
                )),
                arguments: None,
                working_dir: None,
                target_exists: true,
            },
            Some(crate::owner::PeVersionInfo {
                company_name: Some("AcmeCorp".to_string()),
                product_name: Some("PopWidget".to_string()),
                file_description: None,
            }),
        );
        let identity = extract_observation_scan_identity(&shortcut, &locations);
        assert!(identity.product_names.iter().any(|p| p == "PopWidget"));
        assert!(identity.vendor_names.iter().any(|v| v == "AcmeCorp"));
        assert!(!identity.anchor_paths.is_empty());

        let (_id, name, plan) = build_observation_scan_plan(&shortcut, &identity, &locations);
        assert_eq!(name, "PopWidget");
        assert!(
            plan.paths
                .iter()
                .all(|root| root.ownership == OwnershipEvidence::NameMatch)
        );

        let system_obs =
            crate::owner::OwnerObservation::path(r"C:\Windows\System32\rundll32.exe", false);
        let sys_identity = extract_observation_scan_identity(&system_obs, &locations);
        assert!(sys_identity.product_names.is_empty());
        let (_id, _name, sys_plan) =
            build_observation_scan_plan(&system_obs, &sys_identity, &locations);
        assert!(sys_plan.is_empty());
    }
}
