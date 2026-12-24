//! Occupancy checks for leftover filesystem targets.
//!
//! The platform layer reports raw observations; the pure logic here turns
//! them into per-target states where "not checked" is never treated as free.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::leftover::LeftoverTarget;
use crate::windows_path::NormalizedPath;

/// The kind of application or service reported by the Restart Manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OccupierKind {
    MainWindow,
    OtherWindow,
    Service,
    Explorer,
    Console,
    Critical,
    Other,
}

/// A running process that is holding one or more targets open.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OccupyingProcess {
    pub process_id: u32,
    /// Process creation time in Windows FILETIME ticks, used to tell a reused pid apart.
    pub start_time_ticks: u64,
    #[serde(default)]
    pub app_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
    pub kind: OccupierKind,
    #[serde(default)]
    pub restartable: bool,
}

impl OccupyingProcess {
    pub fn identity(&self) -> (u32, u64) {
        (self.process_id, self.start_time_ticks)
    }

    fn sort_name(&self) -> String {
        let name = if self.app_name.is_empty() {
            self.service_name.as_deref().unwrap_or("")
        } else {
            self.app_name.as_str()
        };
        name.to_lowercase()
    }
}

/// Deduplicate processes by pid and start time, then order them for display.
pub fn normalize_processes(
    processes: impl IntoIterator<Item = OccupyingProcess>,
) -> Vec<OccupyingProcess> {
    let mut merged: BTreeMap<(u32, u64), OccupyingProcess> = BTreeMap::new();
    for mut process in processes {
        process.app_name = clean_label(&process.app_name);
        process.service_name = process
            .service_name
            .as_deref()
            .map(clean_label)
            .filter(|name| !name.is_empty());
        merged
            .entry(process.identity())
            .and_modify(|existing| {
                if existing.app_name.is_empty() {
                    existing.app_name = process.app_name.clone();
                }
                if existing.service_name.is_none() {
                    existing.service_name = process.service_name.clone();
                }
                if existing.kind == OccupierKind::Other && process.kind != OccupierKind::Other {
                    existing.kind = process.kind;
                }
                existing.restartable |= process.restartable;
            })
            .or_insert(process);
    }
    let mut processes: Vec<OccupyingProcess> = merged.into_values().collect();
    processes.sort_by(|left, right| {
        (left.sort_name(), left.process_id, left.start_time_ticks).cmp(&(
            right.sort_name(),
            right.process_id,
            right.start_time_ticks,
        ))
    });
    processes
}

fn clean_label(value: &str) -> String {
    value.replace('\0', "").trim().to_string()
}

/// Why an occupancy check could not prove that a target is free.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OccupancyUnknownReason {
    InvalidPath,
    ReparsePoint,
    AccessDenied,
    IoError,
    TooManyEntries,
    TooDeep,
    TimedOut,
    QueryFailed { code: u32 },
    NotChecked,
    Unsupported,
}

/// Occupancy state of one leftover target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum OccupancyState {
    Free,
    Occupied {
        processes: Vec<OccupyingProcess>,
        /// True when the directory-handle probe found the directory itself held open.
        #[serde(default)]
        directory_in_use: bool,
    },
    Unknown {
        reason: OccupancyUnknownReason,
    },
    /// Registry targets do not have file-handle occupancy.
    NotApplicable,
}

impl OccupancyState {
    pub fn is_free(&self) -> bool {
        matches!(self, Self::Free)
    }

    pub fn is_occupied(&self) -> bool {
        matches!(self, Self::Occupied { .. })
    }

    pub fn processes(&self) -> &[OccupyingProcess] {
        match self {
            Self::Occupied { processes, .. } => processes,
            _ => &[],
        }
    }

    /// Whether cleanup must stop for this target until the holder goes away.
    pub fn blocks_cleanup(&self) -> bool {
        matches!(self, Self::Occupied { .. } | Self::Unknown { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetOccupancy {
    pub target: LeftoverTarget,
    pub state: OccupancyState,
}

impl TargetOccupancy {
    pub fn is_free(&self) -> bool {
        self.state.is_free()
    }

    pub fn processes(&self) -> &[OccupyingProcess] {
        self.state.processes()
    }

    pub fn blocks_cleanup(&self) -> bool {
        self.state.blocks_cleanup()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OccupancyCounts {
    pub free: usize,
    pub occupied: usize,
    pub unknown: usize,
    pub not_applicable: usize,
}

impl OccupancyCounts {
    pub fn total(self) -> usize {
        self.free + self.occupied + self.unknown + self.not_applicable
    }
}

/// Per-target occupancy results, ordered by target key.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OccupancyReport {
    pub items: Vec<TargetOccupancy>,
}

impl OccupancyReport {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn item(&self, target: &LeftoverTarget) -> Option<&TargetOccupancy> {
        let key = target.sort_key();
        self.items.iter().find(|item| item.target.sort_key() == key)
    }

    pub fn counts(&self) -> OccupancyCounts {
        let mut counts = OccupancyCounts::default();
        for item in &self.items {
            match item.state {
                OccupancyState::Free => counts.free += 1,
                OccupancyState::Occupied { .. } => counts.occupied += 1,
                OccupancyState::Unknown { .. } => counts.unknown += 1,
                OccupancyState::NotApplicable => counts.not_applicable += 1,
            }
        }
        counts
    }

    pub fn has_blockers(&self) -> bool {
        self.items.iter().any(TargetOccupancy::blocks_cleanup)
    }

    pub fn blocking_items(&self) -> impl Iterator<Item = &TargetOccupancy> {
        self.items.iter().filter(|item| item.blocks_cleanup())
    }

    /// Unique occupiers across every occupied target, ordered for display.
    pub fn occupied_processes(&self) -> Vec<OccupyingProcess> {
        normalize_processes(
            self.items
                .iter()
                .flat_map(|item| item.state.processes().iter().cloned()),
        )
    }
}

/// What the platform observed for one filesystem path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathInspection {
    pub path: PathBuf,
    pub outcome: PathInspectionOutcome,
}

impl PathInspection {
    pub fn missing(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            outcome: PathInspectionOutcome::Missing,
        }
    }

    pub fn inspected(
        path: impl Into<PathBuf>,
        processes: Vec<OccupyingProcess>,
        directory_in_use: bool,
        incomplete: Option<OccupancyUnknownReason>,
    ) -> Self {
        Self {
            path: path.into(),
            outcome: PathInspectionOutcome::Inspected {
                processes,
                directory_in_use,
                incomplete,
            },
        }
    }

    pub fn failed(path: impl Into<PathBuf>, reason: OccupancyUnknownReason) -> Self {
        Self {
            path: path.into(),
            outcome: PathInspectionOutcome::Failed { reason },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PathInspectionOutcome {
    Missing,
    Inspected {
        processes: Vec<OccupyingProcess>,
        #[serde(default)]
        directory_in_use: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        incomplete: Option<OccupancyUnknownReason>,
    },
    Failed {
        reason: OccupancyUnknownReason,
    },
}

/// Filesystem paths worth inspecting for the given targets, deduplicated and sorted.
pub fn filesystem_paths_for_occupancy(targets: &[LeftoverTarget]) -> Vec<PathBuf> {
    let mut paths: BTreeMap<String, PathBuf> = BTreeMap::new();
    for target in targets {
        let LeftoverTarget::FileSystem(path) = target else {
            continue;
        };
        let Ok(normalized) = NormalizedPath::parse(path) else {
            continue;
        };
        paths
            .entry(normalized.as_str().to_string())
            .or_insert_with(|| path.clone());
    }
    paths.into_values().collect()
}

/// Turn platform observations into per-target occupancy states.
pub fn evaluate_occupancy(
    targets: &[LeftoverTarget],
    inspections: impl IntoIterator<Item = PathInspection>,
) -> OccupancyReport {
    let mut outcomes: BTreeMap<String, PathInspectionOutcome> = BTreeMap::new();
    for inspection in inspections {
        let key = inspection_key(&inspection.path);
        match outcomes.entry(key) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(inspection.outcome);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                let merged = merge_outcomes(entry.get().clone(), inspection.outcome);
                entry.insert(merged);
            }
        }
    }

    let mut unique_targets: BTreeMap<String, LeftoverTarget> = BTreeMap::new();
    for target in targets {
        unique_targets
            .entry(target.sort_key())
            .or_insert_with(|| target.clone());
    }

    let items = unique_targets
        .into_values()
        .map(|target| {
            let state = target_state(&target, &outcomes);
            TargetOccupancy { target, state }
        })
        .collect();
    OccupancyReport { items }
}

fn target_state(
    target: &LeftoverTarget,
    outcomes: &BTreeMap<String, PathInspectionOutcome>,
) -> OccupancyState {
    let LeftoverTarget::FileSystem(path) = target else {
        return OccupancyState::NotApplicable;
    };
    let Ok(normalized) = NormalizedPath::parse(path) else {
        return OccupancyState::Unknown {
            reason: OccupancyUnknownReason::InvalidPath,
        };
    };
    let Some(outcome) = outcomes.get(normalized.as_str()) else {
        return OccupancyState::Unknown {
            reason: OccupancyUnknownReason::NotChecked,
        };
    };
    match outcome {
        PathInspectionOutcome::Missing => OccupancyState::Free,
        PathInspectionOutcome::Failed { reason } => OccupancyState::Unknown {
            reason: reason.clone(),
        },
        PathInspectionOutcome::Inspected {
            processes,
            directory_in_use,
            incomplete,
        } => {
            let processes = normalize_processes(processes.iter().cloned());
            if !processes.is_empty() || *directory_in_use {
                OccupancyState::Occupied {
                    processes,
                    directory_in_use: *directory_in_use,
                }
            } else if let Some(reason) = incomplete {
                OccupancyState::Unknown {
                    reason: reason.clone(),
                }
            } else {
                OccupancyState::Free
            }
        }
    }
}

fn inspection_key(path: &Path) -> String {
    NormalizedPath::parse(path)
        .map(|normalized| normalized.as_str().to_string())
        .unwrap_or_else(|_| format!("invalid:{}", path.to_string_lossy().to_lowercase()))
}

fn merge_outcomes(
    left: PathInspectionOutcome,
    right: PathInspectionOutcome,
) -> PathInspectionOutcome {
    match (left, right) {
        (PathInspectionOutcome::Failed { reason }, _) => PathInspectionOutcome::Failed { reason },
        (_, PathInspectionOutcome::Failed { reason }) => PathInspectionOutcome::Failed { reason },
        (PathInspectionOutcome::Missing, other) => other,
        (other, PathInspectionOutcome::Missing) => other,
        (
            PathInspectionOutcome::Inspected {
                mut processes,
                directory_in_use: left_directory,
                incomplete: left_incomplete,
            },
            PathInspectionOutcome::Inspected {
                processes: right_processes,
                directory_in_use: right_directory,
                incomplete: right_incomplete,
            },
        ) => {
            processes.extend(right_processes);
            PathInspectionOutcome::Inspected {
                processes,
                directory_in_use: left_directory || right_directory,
                incomplete: left_incomplete.or(right_incomplete),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{RegistryHive, RegistryView};
    use crate::snapshot::RegistryKeyRef;

    fn fs_target(path: &str) -> LeftoverTarget {
        LeftoverTarget::FileSystem(PathBuf::from(path))
    }

    fn registry_target() -> LeftoverTarget {
        LeftoverTarget::RegistryKey(RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso",
        ))
    }

    fn process(pid: u32, start: u64, name: &str) -> OccupyingProcess {
        OccupyingProcess {
            process_id: pid,
            start_time_ticks: start,
            app_name: name.to_string(),
            service_name: None,
            kind: OccupierKind::MainWindow,
            restartable: false,
        }
    }

    #[test]
    fn collects_only_valid_unique_filesystem_paths() {
        let targets = vec![
            fs_target(r"C:\Program Files\Contoso"),
            fs_target(r"c:\program files\contoso\"),
            fs_target(r"C:\Program Files\Contoso\..\Other"),
            registry_target(),
            fs_target(r"C:\Users\Contoso\AppData\Local\Contoso"),
        ];

        let paths = filesystem_paths_for_occupancy(&targets);

        assert_eq!(
            paths,
            vec![
                PathBuf::from(r"C:\Program Files\Contoso"),
                PathBuf::from(r"C:\Users\Contoso\AppData\Local\Contoso"),
            ]
        );
    }

    #[test]
    fn inspects_clean_filesystem_targets_and_marks_registry_not_applicable() {
        let targets = vec![fs_target(r"C:\Program Files\Contoso"), registry_target()];

        let report = evaluate_occupancy(
            &targets,
            vec![PathInspection::inspected(
                r"C:\Program Files\Contoso",
                Vec::new(),
                false,
                None,
            )],
        );

        assert_eq!(report.items.len(), 2);
        assert!(!report.has_blockers());
        assert_eq!(
            report
                .item(&fs_target(r"C:\Program Files\Contoso"))
                .expect("fs item")
                .state,
            OccupancyState::Free
        );
        assert_eq!(
            report
                .item(&registry_target())
                .expect("registry item")
                .state,
            OccupancyState::NotApplicable
        );
        assert_eq!(
            report.counts(),
            OccupancyCounts {
                free: 1,
                occupied: 0,
                unknown: 0,
                not_applicable: 1,
            }
        );
        assert!(
            !report
                .item(&registry_target())
                .expect("registry item")
                .blocks_cleanup()
        );
    }

    #[test]
    fn reports_occupying_processes_sorted_and_deduplicated() {
        let mut service = process(20, 99, "");
        service.service_name = Some(" ContosoSvc ".to_string());
        service.kind = OccupierKind::Service;
        service.restartable = true;
        let target = fs_target(r"C:\Program Files\Contoso");
        let report = evaluate_occupancy(
            std::slice::from_ref(&target),
            vec![PathInspection::inspected(
                r"C:\Program Files\Contoso",
                vec![
                    process(30, 7, "contoso.exe"),
                    service.clone(),
                    process(30, 7, "Contoso Editor"),
                ],
                false,
                Some(OccupancyUnknownReason::TimedOut),
            )],
        );

        let item = report.item(&target).expect("item");
        assert!(item.blocks_cleanup());
        let OccupancyState::Occupied {
            processes,
            directory_in_use,
        } = &item.state
        else {
            panic!("expected occupied state");
        };
        assert!(!directory_in_use);
        assert_eq!(processes.len(), 2);
        assert_eq!(processes[0].app_name, "contoso.exe");
        assert_eq!(processes[0].identity(), (30, 7));
        assert_eq!(processes[1].app_name, "");
        assert_eq!(processes[1].service_name.as_deref(), Some("ContosoSvc"));
        assert_eq!(processes[1].identity(), (20, 99));
        assert_eq!(processes[1].kind, OccupierKind::Service);
        assert!(processes[1].restartable);

        assert_eq!(report.counts().occupied, 1);
        assert_eq!(report.occupied_processes().len(), 2);
    }

    #[test]
    fn distinguishes_reused_pids_and_merges_duplicate_process_entries() {
        let mut duplicate = process(30, 7, "");
        duplicate.kind = OccupierKind::Other;
        let mut original = process(30, 7, "Contoso");
        original.service_name = Some("ContosoSvc".to_string());
        let processes = normalize_processes(vec![
            duplicate,
            process(30, 8, "Contoso New"),
            original,
            process(10, 1, "Alpha"),
        ]);

        assert_eq!(processes.len(), 3);
        assert_eq!(processes[0].app_name, "Alpha");
        let merged = processes
            .iter()
            .find(|process| process.identity() == (30, 7))
            .expect("merged");
        assert_eq!(merged.app_name, "Contoso");
        assert_eq!(merged.service_name.as_deref(), Some("ContosoSvc"));
        assert_eq!(merged.kind, OccupierKind::MainWindow);
        assert!(
            processes
                .iter()
                .any(|process| process.identity() == (30, 8))
        );
    }

    #[test]
    fn directory_in_use_without_named_process_still_blocks_cleanup() {
        let target = fs_target(r"C:\Program Files\Contoso");
        let report = evaluate_occupancy(
            std::slice::from_ref(&target),
            vec![PathInspection::inspected(
                r"C:\Program Files\Contoso",
                Vec::new(),
                true,
                None,
            )],
        );

        let item = report.item(&target).expect("item");
        assert_eq!(
            item.state,
            OccupancyState::Occupied {
                processes: Vec::new(),
                directory_in_use: true,
            }
        );
        assert!(report.has_blockers());
    }

    #[test]
    fn incomplete_or_missing_inspection_is_never_reported_free() {
        let targets = vec![
            fs_target(r"C:\Program Files\Contoso\A"),
            fs_target(r"C:\Program Files\Contoso\B"),
            fs_target(r"C:\Program Files\Contoso\C"),
            fs_target(r"C:\Program Files\Contoso\D"),
            fs_target(r"C:\Program Files\Contoso\E"),
        ];
        let report = evaluate_occupancy(
            &targets,
            vec![
                PathInspection::inspected(
                    r"C:\Program Files\Contoso\A",
                    Vec::new(),
                    false,
                    Some(OccupancyUnknownReason::TooManyEntries),
                ),
                PathInspection::failed(
                    r"C:\Program Files\Contoso\B",
                    OccupancyUnknownReason::AccessDenied,
                ),
                PathInspection::missing(r"C:\Program Files\Contoso\C"),
                PathInspection::failed(
                    r"C:\Program Files\Contoso\D",
                    OccupancyUnknownReason::QueryFailed { code: 87 },
                ),
            ],
        );

        assert_eq!(
            report
                .item(&fs_target(r"C:\Program Files\Contoso\A"))
                .expect("A")
                .state,
            OccupancyState::Unknown {
                reason: OccupancyUnknownReason::TooManyEntries,
            }
        );
        assert_eq!(
            report
                .item(&fs_target(r"C:\Program Files\Contoso\B"))
                .expect("B")
                .state,
            OccupancyState::Unknown {
                reason: OccupancyUnknownReason::AccessDenied,
            }
        );
        assert_eq!(
            report
                .item(&fs_target(r"C:\Program Files\Contoso\C"))
                .expect("C")
                .state,
            OccupancyState::Free
        );
        assert_eq!(
            report
                .item(&fs_target(r"C:\Program Files\Contoso\D"))
                .expect("D")
                .state,
            OccupancyState::Unknown {
                reason: OccupancyUnknownReason::QueryFailed { code: 87 },
            }
        );
        assert_eq!(
            report
                .item(&fs_target(r"C:\Program Files\Contoso\E"))
                .expect("E")
                .state,
            OccupancyState::Unknown {
                reason: OccupancyUnknownReason::NotChecked,
            }
        );
        assert_eq!(report.counts().unknown, 4);
        assert_eq!(report.counts().free, 1);
        assert_eq!(report.blocking_items().count(), 4);
    }

    #[test]
    fn rejects_invalid_paths_before_matching_inspections() {
        let report = evaluate_occupancy(
            &[fs_target(r"C:\Program Files\Contoso\..\Other")],
            vec![PathInspection::inspected(
                r"C:\Program Files\Contoso\..\Other",
                Vec::new(),
                false,
                None,
            )],
        );

        assert_eq!(
            report.items,
            vec![TargetOccupancy {
                target: fs_target(r"C:\Program Files\Contoso\..\Other"),
                state: OccupancyState::Unknown {
                    reason: OccupancyUnknownReason::InvalidPath,
                },
            }]
        );
    }

    #[test]
    fn deduplicates_targets_and_merges_observations_for_the_same_path() {
        let targets = vec![
            fs_target(r"C:\Program Files\Contoso"),
            fs_target(r"c:\program files\contoso\"),
        ];
        let report = evaluate_occupancy(
            &targets,
            vec![
                PathInspection::inspected(
                    r"C:\Program Files\Contoso",
                    vec![process(7, 1, "contoso.exe")],
                    false,
                    Some(OccupancyUnknownReason::TooManyEntries),
                ),
                PathInspection::inspected(
                    r"c:\program files\contoso\",
                    vec![process(8, 2, "helper.exe")],
                    true,
                    None,
                ),
            ],
        );

        assert_eq!(report.items.len(), 1);
        let OccupancyState::Occupied {
            processes,
            directory_in_use,
        } = &report.items[0].state
        else {
            panic!("expected occupied state");
        };
        assert!(*directory_in_use);
        assert_eq!(processes.len(), 2);
        assert_eq!(report.occupied_processes().len(), 2);
    }

    #[test]
    fn only_occupied_and_unknown_states_block_cleanup() {
        assert!(!OccupancyState::Free.blocks_cleanup());
        assert!(!OccupancyState::NotApplicable.blocks_cleanup());
        assert!(
            OccupancyState::Occupied {
                processes: Vec::new(),
                directory_in_use: true,
            }
            .blocks_cleanup()
        );
        assert!(
            OccupancyState::Unknown {
                reason: OccupancyUnknownReason::TimedOut,
            }
            .blocks_cleanup()
        );
    }
}
