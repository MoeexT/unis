//! Grouped, selectable preview of classified leftovers.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::leftover::{
    ClassifiedLeftover, LeftoverClass, LeftoverReason, LeftoverReport, LeftoverSource,
    LeftoverTarget, OwnershipEvidence,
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
}
