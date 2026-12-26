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
    #[serde(default = "default_capture_registry_descendants")]
    pub capture_registry_descendants: bool,
}

impl Default for SnapshotPlan {
    fn default() -> Self {
        Self {
            paths: Vec::new(),
            registry: Vec::new(),
            registry_values: Vec::new(),
            capture_registry_descendants: true,
        }
    }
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

/// Build the file and registry roots worth observing before and after uninstalling.
pub fn build_snapshot_plan(app: &InstalledApp, locations: &SystemLocations) -> SnapshotPlan {
    let mut plan = SnapshotPlan::default();

    if let Some(path) = &app.install_location {
        add_path_root(
            &mut plan,
            path.clone(),
            LeftoverSource::InstallLocation,
            OwnershipEvidence::RegisteredInstallLocation,
            locations,
        );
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

    add_name_match_roots(&mut plan, &app.name, locations);
    add_name_match_shortcuts(&mut plan, &app.name, locations);
    add_name_match_registry_roots(&mut plan, &app.name);
    add_name_match_scheduled_task(&mut plan, &app.name, locations);

    plan
}

/// Build a best-effort plan for an application that is no longer listed as installed.
///
/// Every candidate is a name match and therefore requires explicit review.
pub fn build_name_scan_plan(name: &str, locations: &SystemLocations) -> SnapshotPlan {
    let mut plan = SnapshotPlan {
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
    name_search_terms(names, false).into_iter().collect()
}

fn name_search_terms(names: &[String], include_tokens: bool) -> BTreeSet<String> {
    let mut terms = BTreeSet::new();
    for raw in names {
        let name = raw.trim();
        if name.is_empty() || is_global_scan_ignored_name(name) {
            continue;
        }
        let tokens = name_tokens(name);
        if tokens.is_empty() {
            continue;
        }
        terms.insert(name.to_lowercase());
        let compact = compact_name(name);
        if compact.chars().count() >= 3 {
            terms.insert(compact);
        }
        if include_tokens {
            terms.extend(
                tokens
                    .into_iter()
                    .filter(|token| token.chars().count() >= 3),
            );
        }
    }
    terms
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
    )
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
            if normalized.split('\\').count() < 2 {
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
}
