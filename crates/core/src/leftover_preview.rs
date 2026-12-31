//! Grouped, selectable preview of classified leftovers.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::leftover::{
    ClassifiedLeftover, GLOBAL_SCAN_APP_ID, LeftoverClass, LeftoverReason, LeftoverReport,
    LeftoverSource, LeftoverTarget, OwnershipEvidence,
};
use crate::windows_path::NormalizedPath;

/// One leftover entry in the preview, with the observed size when known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftoverPreviewItem {
    pub target: LeftoverTarget,
    pub source: LeftoverSource,
    pub classification: LeftoverClass,
    pub reason: LeftoverReason,
    pub ownership: OwnershipEvidence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

impl LeftoverPreviewItem {
    pub fn key(&self) -> String {
        self.target.sort_key()
    }

    pub fn is_selectable(&self) -> bool {
        self.classification != LeftoverClass::Protected
    }

    pub fn decision(&self) -> CleanupDecision {
        CleanupDecision::from_class(self.classification)
    }

    pub fn impact(&self) -> CleanupImpact {
        if self.classification == LeftoverClass::Protected {
            return CleanupImpact::Protected;
        }
        match self.source {
            LeftoverSource::InstallLocation => CleanupImpact::InstallFiles,
            LeftoverSource::ApplicationData => CleanupImpact::ApplicationData,
            LeftoverSource::Shortcut => CleanupImpact::Shortcut,
            LeftoverSource::UninstallRegistryKey => CleanupImpact::UninstallRegistration,
            LeftoverSource::SoftwareRegistryKey => CleanupImpact::SoftwareSettings,
            LeftoverSource::FileAssociation => CleanupImpact::FileAssociation,
            LeftoverSource::ComRegistryKey => CleanupImpact::ComRegistration,
            LeftoverSource::Service => CleanupImpact::Service,
            LeftoverSource::StartupEntry => CleanupImpact::StartupEntry,
            LeftoverSource::ScheduledTask => CleanupImpact::ScheduledTask,
        }
    }
}

/// The three decisions a cleanup preview leads with, independent of rule categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupDecision {
    Recommended,
    NeedsDecision,
    Untouched,
}

impl CleanupDecision {
    pub const ALL: [Self; 3] = [Self::Recommended, Self::NeedsDecision, Self::Untouched];

    pub fn from_class(class: LeftoverClass) -> Self {
        match class {
            LeftoverClass::SafeToClean => Self::Recommended,
            LeftoverClass::NeedsReview => Self::NeedsDecision,
            LeftoverClass::Protected => Self::Untouched,
        }
    }

    pub fn class(self) -> LeftoverClass {
        match self {
            Self::Recommended => LeftoverClass::SafeToClean,
            Self::NeedsDecision => LeftoverClass::NeedsReview,
            Self::Untouched => LeftoverClass::Protected,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Recommended => 0,
            Self::NeedsDecision => 1,
            Self::Untouched => 2,
        }
    }
}

/// Plain-language consequence of acting on one candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupImpact {
    InstallFiles,
    ApplicationData,
    Shortcut,
    UninstallRegistration,
    SoftwareSettings,
    FileAssociation,
    ComRegistration,
    Service,
    StartupEntry,
    ScheduledTask,
    Protected,
}

impl CleanupImpact {
    pub fn index(self) -> usize {
        match self {
            Self::InstallFiles => 0,
            Self::ApplicationData => 1,
            Self::Shortcut => 2,
            Self::UninstallRegistration => 3,
            Self::SoftwareSettings => 4,
            Self::FileAssociation => 5,
            Self::ComRegistration => 6,
            Self::Service => 7,
            Self::StartupEntry => 8,
            Self::ScheduledTask => 9,
            Self::Protected => 10,
        }
    }
}

/// One inferred application inside a decision section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InferredAppGroup {
    pub key: String,
    /// Empty when no reliable app name could be inferred from the targets.
    pub app_name: String,
    pub item_indices: Vec<usize>,
    pub evidence: Vec<OwnershipEvidence>,
    pub possible_impacts: Vec<CleanupImpact>,
    pub size_bytes: u64,
}

/// Candidates leading with the same decision, grouped by inferred application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupDecisionSection {
    pub decision: CleanupDecision,
    pub apps: Vec<InferredAppGroup>,
    pub item_count: usize,
    pub size_bytes: u64,
}

/// Evidence-based cleanup view shared by the interface and CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupDecisionGroups {
    pub sections: Vec<CleanupDecisionSection>,
}

impl From<&ClassifiedLeftover> for LeftoverPreviewItem {
    fn from(item: &ClassifiedLeftover) -> Self {
        Self {
            target: item.candidate.target.clone(),
            source: item.candidate.source,
            classification: item.classification,
            reason: item.reason,
            ownership: item.candidate.ownership,
            size_bytes: item.observed_size_bytes,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LeftoverCounts {
    pub safe_to_clean: usize,
    pub needs_review: usize,
    pub protected: usize,
}

impl LeftoverCounts {
    pub fn total(self) -> usize {
        self.safe_to_clean + self.needs_review + self.protected
    }

    pub fn get(self, class: LeftoverClass) -> usize {
        match class {
            LeftoverClass::SafeToClean => self.safe_to_clean,
            LeftoverClass::NeedsReview => self.needs_review,
            LeftoverClass::Protected => self.protected,
        }
    }
}

/// Immutable preview ordered by classification and target key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftoverPreview {
    pub app_id: String,
    pub app_name: String,
    pub items: Vec<LeftoverPreviewItem>,
}

impl LeftoverPreview {
    pub fn from_report(report: &LeftoverReport) -> Self {
        let mut seen = BTreeSet::new();
        let mut items: Vec<LeftoverPreviewItem> = report
            .items
            .iter()
            .map(LeftoverPreviewItem::from)
            .filter(|item| seen.insert(item.key()))
            .collect();
        items.sort_by(|left, right| {
            (left.classification.index(), left.key())
                .cmp(&(right.classification.index(), right.key()))
        });
        Self {
            app_id: report.app_id.clone(),
            app_name: report.app_name.clone(),
            items,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn item(&self, key: &str) -> Option<&LeftoverPreviewItem> {
        self.items.iter().find(|item| item.key() == key)
    }

    /// Keep only the items whose target key is present in `retained_keys`.
    pub fn retain_keys(&self, retained_keys: &BTreeSet<String>) -> Self {
        Self {
            app_id: self.app_id.clone(),
            app_name: self.app_name.clone(),
            items: self
                .items
                .iter()
                .filter(|item| retained_keys.contains(&item.key()))
                .cloned()
                .collect(),
        }
    }

    pub fn items_in(&self, class: LeftoverClass) -> impl Iterator<Item = &LeftoverPreviewItem> {
        self.items
            .iter()
            .filter(move |item| item.classification == class)
    }

    pub fn count(&self, class: LeftoverClass) -> usize {
        self.items_in(class).count()
    }

    pub fn counts(&self) -> LeftoverCounts {
        LeftoverCounts {
            safe_to_clean: self.count(LeftoverClass::SafeToClean),
            needs_review: self.count(LeftoverClass::NeedsReview),
            protected: self.count(LeftoverClass::Protected),
        }
    }

    /// Replace only the keys present in `verified_keys` with their freshly
    /// evaluated results from `verified_report`, dropping verified keys that
    /// no longer exist and leaving unverified items untouched.
    pub fn apply_verified_subset(
        &self,
        verified_keys: &BTreeSet<String>,
        verified_report: &LeftoverReport,
    ) -> Self {
        let verified_preview = Self::from_report(verified_report);
        let mut verified_map: BTreeMap<String, LeftoverPreviewItem> = verified_preview
            .items
            .into_iter()
            .map(|item| (item.key(), item))
            .collect();
        let mut items = Vec::with_capacity(self.items.len());
        for existing in &self.items {
            let key = existing.key();
            if verified_keys.contains(&key) {
                if let Some(updated) = verified_map.remove(&key) {
                    items.push(updated);
                }
            } else {
                items.push(existing.clone());
            }
        }
        items.sort_by(|left, right| {
            (left.classification.index(), left.key())
                .cmp(&(right.classification.index(), right.key()))
        });
        Self {
            app_id: self.app_id.clone(),
            app_name: self.app_name.clone(),
            items,
        }
    }

    /// Lead with recommended, needs-decision, and untouched groups, each split by
    /// the application inferred from the candidate itself.
    pub fn decision_groups(&self) -> CleanupDecisionGroups {
        let global = self.app_id == GLOBAL_SCAN_APP_ID;
        let mut sections = Vec::new();
        for decision in CleanupDecision::ALL {
            let mut apps: BTreeMap<String, InferredAppGroup> = BTreeMap::new();
            for (index, item) in self
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| item.decision() == decision)
            {
                let inferred = if global {
                    infer_app_name(item)
                } else {
                    (!self.app_name.trim().is_empty()).then(|| self.app_name.clone())
                };
                let key = inferred
                    .as_deref()
                    .map(app_key)
                    .filter(|key| !key.is_empty())
                    .unwrap_or_else(|| "unidentified".to_string());
                let group = apps.entry(key.clone()).or_insert_with(|| InferredAppGroup {
                    key,
                    app_name: inferred.unwrap_or_default(),
                    item_indices: Vec::new(),
                    evidence: Vec::new(),
                    possible_impacts: Vec::new(),
                    size_bytes: 0,
                });
                group.item_indices.push(index);
                if !group.evidence.contains(&item.ownership) {
                    group.evidence.push(item.ownership);
                }
                let impact = item.impact();
                if !group.possible_impacts.contains(&impact) {
                    group.possible_impacts.push(impact);
                }
            }
            let mut apps: Vec<InferredAppGroup> = apps.into_values().collect();
            for group in &mut apps {
                group
                    .evidence
                    .sort_by_key(|evidence| evidence_rank(*evidence));
                group.possible_impacts.sort_by_key(|impact| impact.index());
                group.size_bytes = distinct_filesystem_bytes(
                    group
                        .item_indices
                        .iter()
                        .filter_map(|index| self.items.get(*index)),
                );
            }
            apps.sort_by(|left, right| {
                right
                    .item_indices
                    .len()
                    .cmp(&left.item_indices.len())
                    .then_with(|| {
                        left.app_name
                            .to_lowercase()
                            .cmp(&right.app_name.to_lowercase())
                    })
                    .then_with(|| left.key.cmp(&right.key))
            });
            if apps.is_empty() {
                continue;
            }
            let item_count = apps.iter().map(|app| app.item_indices.len()).sum();
            sections.push(CleanupDecisionSection {
                decision,
                apps,
                item_count,
                size_bytes: distinct_filesystem_bytes(
                    self.items.iter().filter(|item| item.decision() == decision),
                ),
            });
        }
        CleanupDecisionGroups { sections }
    }
}

fn evidence_rank(evidence: OwnershipEvidence) -> u8 {
    match evidence {
        OwnershipEvidence::RegisteredInstallLocation => 0,
        OwnershipEvidence::RegisteredUninstallEntry => 1,
        OwnershipEvidence::VerifiedAssociation => 2,
        OwnershipEvidence::UserConfirmed => 3,
        OwnershipEvidence::NameMatch => 4,
        OwnershipEvidence::Unknown => 5,
    }
}

fn infer_app_name(item: &LeftoverPreviewItem) -> Option<String> {
    match &item.target {
        LeftoverTarget::FileSystem(path) => path
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .rsplit(['\\', '/'])
            .next()
            .and_then(clean_app_name),
        LeftoverTarget::RegistryKey(key) => infer_registry_app_name(&key.path),
        LeftoverTarget::RegistryValue { key, name } => {
            if !name.trim().is_empty() && name != "(Default)" {
                clean_app_name(name)
            } else {
                infer_registry_app_name(&key.path)
            }
        }
    }
}

fn infer_registry_app_name(path: &str) -> Option<String> {
    path.split(['\\', '/']).find_map(clean_app_name)
}

fn clean_app_name(raw: &str) -> Option<String> {
    let mut candidate = raw.trim().trim_matches(['{', '}']);
    if candidate.is_empty() {
        return None;
    }
    if let Some((stem, extension)) = candidate.rsplit_once('.')
        && !stem.trim().is_empty()
        && !extension.is_empty()
        && extension.len() <= 8
        && extension
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        candidate = stem.trim();
    }
    if candidate.is_empty() || is_generic_container(candidate) || looks_like_identifier(candidate) {
        return None;
    }
    Some(candidate.to_string())
}

fn app_key(name: &str) -> String {
    name.chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_generic_container(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "application"
            | "applications"
            | "uninstall"
            | "run"
            | "runonce"
            | "clsid"
            | "appid"
            | "interface"
            | "software"
            | "microsoft"
            | "windows"
            | "system"
            | "currentversion"
            | "currentcontrolset"
            | "services"
            | "startup"
            | "programs"
            | "program files"
            | "program files (x86)"
            | "programdata"
            | "appdata"
            | "local"
            | "roaming"
            | "temp"
            | "cache"
            | "update"
            | "updates"
            | "common files"
            | "classes"
            | "wow6432node"
            | "policies"
            | "explorer"
            | "shell"
            | "open"
            | "command"
            | "inprocserver32"
            | "localserver32"
            | "approved"
            | "global scan"
    )
}

fn looks_like_identifier(name: &str) -> bool {
    let compact: String = name
        .chars()
        .filter(|character| character.is_ascii_hexdigit())
        .collect();
    let separators_only = name
        .chars()
        .all(|character| character.is_ascii_hexdigit() || character == '-');
    (separators_only && compact.len() >= 16)
        || (name.starts_with('S') && name.split('-').count() >= 4)
}

fn distinct_filesystem_bytes<'a>(items: impl IntoIterator<Item = &'a LeftoverPreviewItem>) -> u64 {
    let mut roots: Vec<(NormalizedPath, u64)> = items
        .into_iter()
        .filter_map(|item| match &item.target {
            LeftoverTarget::FileSystem(path) => {
                let size = item.size_bytes?;
                let normalized = NormalizedPath::parse(path).ok()?;
                Some((normalized, size))
            }
            _ => None,
        })
        .collect();
    roots.sort_by(|left, right| left.0.as_str().cmp(right.0.as_str()));
    let mut kept: Vec<NormalizedPath> = Vec::new();
    let mut total = 0_u64;
    for (path, size) in roots {
        if kept
            .iter()
            .any(|ancestor| ancestor.is_same_or_ancestor_of(&path))
        {
            continue;
        }
        total = total.saturating_add(size);
        kept.push(path);
    }
    total
}

/// A selection cannot include protected or unknown targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeftoverSelectionError {
    UnknownItem(String),
    ProtectedItem(String),
}

impl fmt::Display for LeftoverSelectionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownItem(key) => write!(formatter, "unknown leftover item: {key}"),
            Self::ProtectedItem(key) => write!(formatter, "leftover item is protected: {key}"),
        }
    }
}

impl std::error::Error for LeftoverSelectionError {}

/// Mutable selection over a preview. Defaults to safe-to-clean items only.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LeftoverSelection {
    selected: BTreeSet<String>,
}

impl LeftoverSelection {
    pub fn for_preview(preview: &LeftoverPreview) -> Self {
        let selected = preview
            .items_in(LeftoverClass::SafeToClean)
            .map(LeftoverPreviewItem::key)
            .collect();
        Self { selected }
    }

    pub fn is_selected(&self, key: &str) -> bool {
        self.selected.contains(key)
    }

    pub fn selected_count(&self) -> usize {
        self.selected.len()
    }

    pub fn selected_keys(&self) -> impl Iterator<Item = &str> {
        self.selected.iter().map(String::as_str)
    }

    pub fn set(
        &mut self,
        preview: &LeftoverPreview,
        key: &str,
        selected: bool,
    ) -> Result<(), LeftoverSelectionError> {
        let item = preview
            .item(key)
            .ok_or_else(|| LeftoverSelectionError::UnknownItem(key.to_string()))?;
        if selected {
            if !item.is_selectable() {
                return Err(LeftoverSelectionError::ProtectedItem(key.to_string()));
            }
            self.selected.insert(key.to_string());
        } else {
            self.selected.remove(key);
        }
        Ok(())
    }

    pub fn toggle(
        &mut self,
        preview: &LeftoverPreview,
        key: &str,
    ) -> Result<bool, LeftoverSelectionError> {
        let next = !self.is_selected(key);
        self.set(preview, key, next)?;
        Ok(next)
    }

    pub fn reset_to_defaults(&mut self, preview: &LeftoverPreview) {
        *self = Self::for_preview(preview);
    }

    /// Re-apply explicit choices from an earlier preview to items that still exist.
    ///
    /// Items present in the earlier preview keep their exact selected state,
    /// including cleared choices. Items that were not in the earlier preview
    /// keep the default for their classification.
    pub fn preserve_from(
        &mut self,
        preview: &LeftoverPreview,
        previous_preview: &LeftoverPreview,
        previous_selection: &LeftoverSelection,
    ) {
        let previous_keys: BTreeSet<String> = previous_preview
            .items
            .iter()
            .map(LeftoverPreviewItem::key)
            .collect();
        self.selected = preview
            .items
            .iter()
            .filter(|item| item.is_selectable())
            .filter_map(|item| {
                let key = item.key();
                let selected = if previous_keys.contains(&key) {
                    previous_selection.is_selected(&key)
                } else {
                    item.classification == LeftoverClass::SafeToClean
                };
                selected.then_some(key)
            })
            .collect();
    }

    pub fn clear(&mut self) {
        self.selected.clear();
    }

    pub fn selected_items<'a>(
        &'a self,
        preview: &'a LeftoverPreview,
    ) -> impl Iterator<Item = &'a LeftoverPreviewItem> + 'a {
        preview
            .items
            .iter()
            .filter(move |item| item.is_selectable() && self.selected.contains(&item.key()))
    }

    pub fn selected_targets(&self, preview: &LeftoverPreview) -> Vec<LeftoverTarget> {
        self.selected_items(preview)
            .map(|item| item.target.clone())
            .collect()
    }

    pub fn summary(&self, preview: &LeftoverPreview) -> LeftoverSelectionSummary {
        let counts = preview.counts();
        let mut selected_safe = 0;
        let mut selected_review = 0;
        for item in self.selected_items(preview) {
            match item.classification {
                LeftoverClass::SafeToClean => selected_safe += 1,
                LeftoverClass::NeedsReview => selected_review += 1,
                LeftoverClass::Protected => {}
            }
        }
        LeftoverSelectionSummary {
            selected_count: selected_safe + selected_review,
            selected_safe,
            selected_review,
            total_safe: counts.safe_to_clean,
            total_review: counts.needs_review,
            total_protected: counts.protected,
            selected_bytes: selected_filesystem_bytes(self, preview),
        }
    }
}

/// Counts and estimated reclaimable bytes for the current selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LeftoverSelectionSummary {
    pub selected_count: usize,
    pub selected_safe: usize,
    pub selected_review: usize,
    pub total_safe: usize,
    pub total_review: usize,
    pub total_protected: usize,
    pub selected_bytes: u64,
}

fn selected_filesystem_bytes(selection: &LeftoverSelection, preview: &LeftoverPreview) -> u64 {
    let mut roots: Vec<(NormalizedPath, u64)> = selection
        .selected_items(preview)
        .filter_map(|item| match &item.target {
            LeftoverTarget::FileSystem(path) => {
                let size = item.size_bytes?;
                let normalized = NormalizedPath::parse(path).ok()?;
                Some((normalized, size))
            }
            _ => None,
        })
        .collect();
    roots.sort_by(|left, right| left.0.as_str().cmp(right.0.as_str()));

    let mut kept: Vec<NormalizedPath> = Vec::new();
    let mut total = 0_u64;
    for (path, size) in roots {
        if kept
            .iter()
            .any(|ancestor| ancestor.is_same_or_ancestor_of(&path))
        {
            continue;
        }
        total = total.saturating_add(size);
        kept.push(path);
    }
    total
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::leftover::{LeftoverCandidate, PathFacts};
    use crate::snapshot::RegistryKeyRef;
    use crate::{RegistryHive, RegistryView};

    fn classified(
        target: LeftoverTarget,
        source: LeftoverSource,
        ownership: OwnershipEvidence,
        classification: LeftoverClass,
        reason: LeftoverReason,
        size: Option<u64>,
    ) -> ClassifiedLeftover {
        ClassifiedLeftover {
            candidate: LeftoverCandidate {
                target,
                source,
                ownership,
                path_facts: Some(PathFacts::default()),
            },
            classification,
            reason,
            observed_size_bytes: size,
        }
    }

    fn fs_item(
        path: &str,
        classification: LeftoverClass,
        source: LeftoverSource,
        reason: LeftoverReason,
        size: Option<u64>,
    ) -> ClassifiedLeftover {
        classified(
            LeftoverTarget::FileSystem(PathBuf::from(path)),
            source,
            if classification == LeftoverClass::NeedsReview {
                OwnershipEvidence::NameMatch
            } else {
                OwnershipEvidence::VerifiedAssociation
            },
            classification,
            reason,
            size,
        )
    }

    fn registry_item(classification: LeftoverClass) -> ClassifiedLeftover {
        classified(
            LeftoverTarget::RegistryKey(RegistryKeyRef::new(
                RegistryHive::CurrentUser,
                RegistryView::Registry64,
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso",
            )),
            LeftoverSource::UninstallRegistryKey,
            OwnershipEvidence::RegisteredUninstallEntry,
            classification,
            LeftoverReason::RegisteredUninstallKey,
            None,
        )
    }

    fn report(items: Vec<ClassifiedLeftover>) -> LeftoverReport {
        LeftoverReport {
            app_id: "registry:hkcu:64:Contoso".to_string(),
            app_name: "Contoso Editor".to_string(),
            items,
            diff: None,
        }
    }

    #[test]
    fn groups_report_items_by_classification_and_deduplicates() {
        let report = report(vec![
            fs_item(
                r"C:\Users\Contoso\AppData\Local\Contoso",
                LeftoverClass::NeedsReview,
                LeftoverSource::ApplicationData,
                LeftoverReason::NameMatchRequiresReview,
                Some(256),
            ),
            registry_item(LeftoverClass::SafeToClean),
            fs_item(
                r"C:\Program Files\Contoso",
                LeftoverClass::SafeToClean,
                LeftoverSource::InstallLocation,
                LeftoverReason::RegisteredInstallLocation,
                Some(1536),
            ),
            fs_item(
                r"C:\Windows\System32\Contoso",
                LeftoverClass::Protected,
                LeftoverSource::InstallLocation,
                LeftoverReason::ProtectedSystemDirectory,
                Some(64),
            ),
            fs_item(
                r"C:\Program Files\Contoso",
                LeftoverClass::SafeToClean,
                LeftoverSource::InstallLocation,
                LeftoverReason::RegisteredInstallLocation,
                Some(1536),
            ),
        ]);

        let preview = LeftoverPreview::from_report(&report);

        assert_eq!(preview.app_name, "Contoso Editor");
        assert_eq!(
            preview.items,
            vec![
                LeftoverPreviewItem {
                    target: LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso")),
                    source: LeftoverSource::InstallLocation,
                    classification: LeftoverClass::SafeToClean,
                    reason: LeftoverReason::RegisteredInstallLocation,
                    ownership: OwnershipEvidence::VerifiedAssociation,
                    size_bytes: Some(1536),
                },
                LeftoverPreviewItem {
                    target: LeftoverTarget::RegistryKey(RegistryKeyRef::new(
                        RegistryHive::CurrentUser,
                        RegistryView::Registry64,
                        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso",
                    )),
                    source: LeftoverSource::UninstallRegistryKey,
                    classification: LeftoverClass::SafeToClean,
                    reason: LeftoverReason::RegisteredUninstallKey,
                    ownership: OwnershipEvidence::RegisteredUninstallEntry,
                    size_bytes: None,
                },
                LeftoverPreviewItem {
                    target: LeftoverTarget::FileSystem(PathBuf::from(
                        r"C:\Users\Contoso\AppData\Local\Contoso",
                    )),
                    source: LeftoverSource::ApplicationData,
                    classification: LeftoverClass::NeedsReview,
                    reason: LeftoverReason::NameMatchRequiresReview,
                    ownership: OwnershipEvidence::NameMatch,
                    size_bytes: Some(256),
                },
                LeftoverPreviewItem {
                    target: LeftoverTarget::FileSystem(PathBuf::from(
                        r"C:\Windows\System32\Contoso",
                    )),
                    source: LeftoverSource::InstallLocation,
                    classification: LeftoverClass::Protected,
                    reason: LeftoverReason::ProtectedSystemDirectory,
                    ownership: OwnershipEvidence::VerifiedAssociation,
                    size_bytes: Some(64),
                },
            ]
        );
        assert_eq!(
            preview.counts(),
            LeftoverCounts {
                safe_to_clean: 2,
                needs_review: 1,
                protected: 1,
            }
        );
        assert_eq!(preview.counts().total(), 4);
        assert_eq!(preview.count(LeftoverClass::NeedsReview), 1);
        assert_eq!(
            preview
                .items_in(LeftoverClass::Protected)
                .map(LeftoverPreviewItem::key)
                .collect::<Vec<_>>(),
            vec![r"fs:c:\windows\system32\contoso".to_string()]
        );
    }

    #[test]
    fn defaults_to_safe_items_and_rejects_protected_or_unknown_changes() {
        let preview = LeftoverPreview::from_report(&report(vec![
            fs_item(
                r"C:\Program Files\Contoso",
                LeftoverClass::SafeToClean,
                LeftoverSource::InstallLocation,
                LeftoverReason::RegisteredInstallLocation,
                Some(1536),
            ),
            fs_item(
                r"C:\Users\Contoso\AppData\Local\Contoso",
                LeftoverClass::NeedsReview,
                LeftoverSource::ApplicationData,
                LeftoverReason::NameMatchRequiresReview,
                Some(256),
            ),
            fs_item(
                r"C:\Program Files\Contoso\link",
                LeftoverClass::Protected,
                LeftoverSource::InstallLocation,
                LeftoverReason::ReparsePoint,
                Some(0),
            ),
        ]));
        let safe_key = r"fs:c:\program files\contoso".to_string();
        let review_key = r"fs:c:\users\contoso\appdata\local\contoso".to_string();
        let protected_key = r"fs:c:\program files\contoso\link".to_string();

        let mut selection = LeftoverSelection::for_preview(&preview);
        assert!(selection.is_selected(&safe_key));
        assert!(!selection.is_selected(&review_key));
        assert!(!selection.is_selected(&protected_key));
        assert_eq!(selection.selected_count(), 1);

        assert_eq!(selection.toggle(&preview, &review_key), Ok(true));
        assert!(selection.is_selected(&review_key));
        assert_eq!(selection.toggle(&preview, &review_key), Ok(false));
        assert_eq!(
            selection.set(&preview, &protected_key, true),
            Err(LeftoverSelectionError::ProtectedItem(protected_key.clone()))
        );
        assert!(!selection.is_selected(&protected_key));
        assert_eq!(
            selection.set(&preview, "fs:c:\\missing", true),
            Err(LeftoverSelectionError::UnknownItem(
                "fs:c:\\missing".to_string()
            ))
        );
        assert!(selection.set(&preview, &safe_key, false).is_ok());
        assert_eq!(selection.selected_count(), 0);

        selection.reset_to_defaults(&preview);
        assert_eq!(selection.selected_count(), 1);
        assert!(selection.is_selected(&safe_key));
        selection.clear();
        assert_eq!(selection.selected_count(), 0);
        assert!(selection.selected_targets(&preview).is_empty());
    }

    #[test]
    fn summary_counts_selection_and_skips_nested_filesystem_targets() {
        let preview = LeftoverPreview::from_report(&report(vec![
            fs_item(
                r"C:\Program Files\Contoso",
                LeftoverClass::SafeToClean,
                LeftoverSource::InstallLocation,
                LeftoverReason::RegisteredInstallLocation,
                Some(1000),
            ),
            fs_item(
                r"C:\Program Files\Contoso\data.bin",
                LeftoverClass::SafeToClean,
                LeftoverSource::InstallLocation,
                LeftoverReason::RegisteredInstallLocation,
                Some(200),
            ),
            fs_item(
                r"C:\ProgramData\Contoso\cache.bin",
                LeftoverClass::SafeToClean,
                LeftoverSource::ApplicationData,
                LeftoverReason::OwnedApplicationData,
                Some(50),
            ),
            fs_item(
                r"C:\Users\Contoso\AppData\Local\Contoso",
                LeftoverClass::NeedsReview,
                LeftoverSource::ApplicationData,
                LeftoverReason::NameMatchRequiresReview,
                Some(300),
            ),
            fs_item(
                r"C:\Windows\System32\Contoso",
                LeftoverClass::Protected,
                LeftoverSource::InstallLocation,
                LeftoverReason::ProtectedSystemDirectory,
                Some(64),
            ),
        ]));
        let review_key = r"fs:c:\users\contoso\appdata\local\contoso".to_string();
        let parent_key = r"fs:c:\program files\contoso".to_string();

        let mut selection = LeftoverSelection::for_preview(&preview);
        let summary = selection.summary(&preview);
        assert_eq!(
            summary,
            LeftoverSelectionSummary {
                selected_count: 3,
                selected_safe: 3,
                selected_review: 0,
                total_safe: 3,
                total_review: 1,
                total_protected: 1,
                selected_bytes: 1050,
            }
        );

        selection
            .toggle(&preview, &review_key)
            .expect("review toggle");
        let summary = selection.summary(&preview);
        assert_eq!(summary.selected_count, 4);
        assert_eq!(summary.selected_review, 1);
        assert_eq!(summary.selected_bytes, 1350);
        assert_eq!(selection.selected_targets(&preview).len(), 4);

        selection
            .set(&preview, &parent_key, false)
            .expect("deselect parent");
        let summary = selection.summary(&preview);
        assert_eq!(summary.selected_count, 3);
        assert_eq!(summary.selected_bytes, 550);
    }

    #[test]
    fn preserving_selection_keeps_cleared_choices_and_defaults_new_items() {
        let previous = LeftoverPreview::from_report(&report(vec![
            fs_item(
                r"C:\Program Files\Contoso\keep",
                LeftoverClass::SafeToClean,
                LeftoverSource::InstallLocation,
                LeftoverReason::RegisteredInstallLocation,
                Some(1024),
            ),
            fs_item(
                r"C:\Program Files\Contoso\cleared",
                LeftoverClass::SafeToClean,
                LeftoverSource::InstallLocation,
                LeftoverReason::RegisteredInstallLocation,
                Some(1024),
            ),
            fs_item(
                r"C:\Users\Contoso\AppData\Local\Contoso",
                LeftoverClass::NeedsReview,
                LeftoverSource::ApplicationData,
                LeftoverReason::NameMatchRequiresReview,
                Some(512),
            ),
            fs_item(
                r"C:\Program Files\Contoso\link",
                LeftoverClass::Protected,
                LeftoverSource::InstallLocation,
                LeftoverReason::ReparsePoint,
                Some(64),
            ),
        ]));
        let keep = r"fs:c:\program files\contoso\keep".to_string();
        let cleared = r"fs:c:\program files\contoso\cleared".to_string();
        let review = r"fs:c:\users\contoso\appdata\local\contoso".to_string();
        let protected = r"fs:c:\program files\contoso\link".to_string();
        let mut previous_selection = LeftoverSelection::for_preview(&previous);
        previous_selection
            .set(&previous, &cleared, false)
            .expect("clear safe item");
        previous_selection
            .set(&previous, &review, true)
            .expect("select review item");

        let new_safe = r"fs:c:\programdata\contoso".to_string();
        let refreshed = LeftoverPreview::from_report(&report(vec![
            fs_item(
                r"C:\Program Files\Contoso\keep",
                LeftoverClass::SafeToClean,
                LeftoverSource::InstallLocation,
                LeftoverReason::RegisteredInstallLocation,
                Some(1024),
            ),
            fs_item(
                r"C:\Program Files\Contoso\cleared",
                LeftoverClass::SafeToClean,
                LeftoverSource::InstallLocation,
                LeftoverReason::RegisteredInstallLocation,
                Some(1024),
            ),
            fs_item(
                r"C:\Users\Contoso\AppData\Local\Contoso",
                LeftoverClass::NeedsReview,
                LeftoverSource::ApplicationData,
                LeftoverReason::NameMatchRequiresReview,
                Some(512),
            ),
            fs_item(
                r"C:\ProgramData\Contoso",
                LeftoverClass::SafeToClean,
                LeftoverSource::ApplicationData,
                LeftoverReason::OwnedApplicationData,
                Some(256),
            ),
            fs_item(
                r"C:\Program Files\Contoso\link",
                LeftoverClass::Protected,
                LeftoverSource::InstallLocation,
                LeftoverReason::ReparsePoint,
                Some(64),
            ),
        ]));
        let mut selection = LeftoverSelection::for_preview(&refreshed);
        selection.preserve_from(&refreshed, &previous, &previous_selection);

        assert!(selection.is_selected(&keep));
        assert!(!selection.is_selected(&cleared));
        assert!(selection.is_selected(&review));
        assert!(selection.is_selected(&new_safe));
        assert!(!selection.is_selected(&protected));
        assert_eq!(selection.selected_count(), 3);
    }

    #[test]
    fn empty_report_produces_empty_preview() {
        let preview = LeftoverPreview::from_report(&report(Vec::new()));
        assert!(preview.is_empty());
        assert_eq!(preview.counts(), LeftoverCounts::default());
        let selection = LeftoverSelection::for_preview(&preview);
        assert_eq!(
            selection.summary(&preview),
            LeftoverSelectionSummary::default()
        );
    }

    #[test]
    fn decision_groups_lead_with_recommendations_and_infer_global_apps() {
        let mut global = report(vec![
            classified(
                LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\OldApp")),
                LeftoverSource::InstallLocation,
                OwnershipEvidence::RegisteredInstallLocation,
                LeftoverClass::SafeToClean,
                LeftoverReason::RegisteredInstallLocation,
                Some(1000),
            ),
            classified(
                LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\OldApp\OldApp.exe")),
                LeftoverSource::InstallLocation,
                OwnershipEvidence::RegisteredInstallLocation,
                LeftoverClass::SafeToClean,
                LeftoverReason::RegisteredInstallLocation,
                Some(200),
            ),
            classified(
                LeftoverTarget::RegistryKey(RegistryKeyRef::new(
                    RegistryHive::CurrentUser,
                    RegistryView::Registry64,
                    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\OldApp",
                )),
                LeftoverSource::UninstallRegistryKey,
                OwnershipEvidence::RegisteredUninstallEntry,
                LeftoverClass::SafeToClean,
                LeftoverReason::RegisteredUninstallKey,
                None,
            ),
            fs_item(
                r"C:\Users\Contoso\AppData\Roaming\OtherApp",
                LeftoverClass::NeedsReview,
                LeftoverSource::ApplicationData,
                LeftoverReason::NameMatchRequiresReview,
                Some(300),
            ),
            fs_item(
                r"C:\Windows\System32\OtherApp",
                LeftoverClass::Protected,
                LeftoverSource::InstallLocation,
                LeftoverReason::ProtectedSystemDirectory,
                Some(64),
            ),
        ]);
        global.app_id = GLOBAL_SCAN_APP_ID.to_string();
        global.app_name = "Global scan".to_string();
        let preview = LeftoverPreview::from_report(&global);
        let groups = preview.decision_groups();

        assert_eq!(
            groups
                .sections
                .iter()
                .map(|section| section.decision)
                .collect::<Vec<_>>(),
            vec![
                CleanupDecision::Recommended,
                CleanupDecision::NeedsDecision,
                CleanupDecision::Untouched,
            ]
        );
        let recommended = &groups.sections[0];
        assert_eq!(recommended.item_count, 3);
        assert_eq!(recommended.size_bytes, 1000);
        assert_eq!(recommended.apps.len(), 1);
        let old_app = recommended
            .apps
            .iter()
            .find(|app| app.app_name == "OldApp")
            .expect("inferred install folder app");
        assert_eq!(old_app.item_indices.len(), 3);
        assert_eq!(old_app.size_bytes, 1000);
        assert_eq!(
            old_app.evidence,
            vec![
                OwnershipEvidence::RegisteredInstallLocation,
                OwnershipEvidence::RegisteredUninstallEntry,
            ]
        );
        assert_eq!(
            old_app.possible_impacts,
            vec![
                CleanupImpact::InstallFiles,
                CleanupImpact::UninstallRegistration,
            ]
        );

        let untouched = &groups.sections[2];
        assert_eq!(untouched.apps[0].app_name, "OtherApp");
        assert_eq!(
            untouched.apps[0].possible_impacts,
            vec![CleanupImpact::Protected]
        );
    }

    #[test]
    fn decision_groups_keep_the_known_app_and_mark_unidentified_orphans() {
        let known = LeftoverPreview::from_report(&report(vec![
            fs_item(
                r"C:\Program Files\Contoso",
                LeftoverClass::SafeToClean,
                LeftoverSource::InstallLocation,
                LeftoverReason::RegisteredInstallLocation,
                Some(128),
            ),
            fs_item(
                r"C:\Users\Contoso\AppData\Local\Contoso",
                LeftoverClass::NeedsReview,
                LeftoverSource::ApplicationData,
                LeftoverReason::NameMatchRequiresReview,
                Some(64),
            ),
        ]));
        let groups = known.decision_groups();
        assert!(
            groups
                .sections
                .iter()
                .flat_map(|section| &section.apps)
                .all(|app| app.app_name == "Contoso Editor")
        );

        let mut global = report(vec![classified(
            LeftoverTarget::RegistryValue {
                key: RegistryKeyRef::new(
                    RegistryHive::CurrentUser,
                    RegistryView::Registry64,
                    r"Software\Microsoft\Windows\CurrentVersion\Run",
                ),
                name: "(Default)".to_string(),
            },
            LeftoverSource::StartupEntry,
            OwnershipEvidence::NameMatch,
            LeftoverClass::NeedsReview,
            LeftoverReason::NameMatchRequiresReview,
            None,
        )]);
        global.app_id = GLOBAL_SCAN_APP_ID.to_string();
        let preview = LeftoverPreview::from_report(&global);
        let groups = preview.decision_groups();
        let app = &groups.sections[0].apps[0];
        assert_eq!(app.key, "unidentified");
        assert!(app.app_name.is_empty());
        assert_eq!(app.possible_impacts, vec![CleanupImpact::StartupEntry]);
    }

    #[test]
    fn decision_groups_infer_one_app_from_nested_registry_candidates() {
        let candidate = |leaf: &str| {
            classified(
                LeftoverTarget::RegistryKey(RegistryKeyRef::new(
                    RegistryHive::CurrentUser,
                    RegistryView::Registry64,
                    format!(r"Software\Contoso\Leftovers\{leaf}"),
                )),
                LeftoverSource::SoftwareRegistryKey,
                OwnershipEvidence::NameMatch,
                LeftoverClass::NeedsReview,
                LeftoverReason::NameMatchRequiresReview,
                None,
            )
        };
        let mut global = report(vec![candidate("Item00001"), candidate("Item00002")]);
        global.app_id = GLOBAL_SCAN_APP_ID.to_string();
        let preview = LeftoverPreview::from_report(&global);
        let groups = preview.decision_groups();
        let app = &groups.sections[0].apps[0];
        assert_eq!(app.app_name, "Contoso");
        assert_eq!(app.item_indices, vec![0, 1]);
    }
}
