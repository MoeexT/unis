//! Application-level occupancy checks for leftover targets.

use unis_core::{
    LeftoverTarget, OccupancyReport, evaluate_occupancy, filesystem_paths_for_occupancy,
};
use unis_platform::{OccupancyChecker, WindowsOccupancyChecker};

use crate::leftover::LeftoverPreviewSession;

/// Check whether the currently selected leftovers are in use by running processes.
pub fn check_selected_occupancy(session: &LeftoverPreviewSession) -> OccupancyReport {
    check_selected_occupancy_with(session, &WindowsOccupancyChecker::new())
}

/// Check the current selection using an injected occupancy checker.
pub fn check_selected_occupancy_with(
    session: &LeftoverPreviewSession,
    checker: &(impl OccupancyChecker + ?Sized),
) -> OccupancyReport {
    check_occupancy_with(&session.selected_targets(), checker)
}

/// Check whether the given leftover targets are in use by running processes.
pub fn check_occupancy(targets: &[LeftoverTarget]) -> OccupancyReport {
    check_occupancy_with(targets, &WindowsOccupancyChecker::new())
}

/// Check the given targets using an injected occupancy checker.
pub fn check_occupancy_with(
    targets: &[LeftoverTarget],
    checker: &(impl OccupancyChecker + ?Sized),
) -> OccupancyReport {
    let paths = filesystem_paths_for_occupancy(targets);
    let inspections = if paths.is_empty() {
        Vec::new()
    } else {
        checker.inspect(&paths)
    };
    evaluate_occupancy(targets, inspections)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use parking_lot::Mutex;
    use unis_core::{
        ClassifiedLeftover, LeftoverCandidate, LeftoverClass, LeftoverReason, LeftoverReport,
        LeftoverSource, OccupancyState, OccupancyUnknownReason, OccupierKind, OccupyingProcess,
        OwnershipEvidence, PathFacts, PathInspection, RegistryHive, RegistryKeyRef, RegistryView,
    };
    use unis_platform::OccupancyChecker;

    use super::*;
    use crate::leftover::LeftoverPreviewSession;

    struct FakeChecker {
        inspections: Vec<PathInspection>,
        requests: Mutex<Vec<Vec<PathBuf>>>,
    }

    impl FakeChecker {
        fn new(inspections: Vec<PathInspection>) -> Self {
            Self {
                inspections,
                requests: Mutex::new(Vec::new()),
            }
        }
    }

    impl OccupancyChecker for FakeChecker {
        fn inspect(&self, paths: &[PathBuf]) -> Vec<PathInspection> {
            self.requests.lock().push(paths.to_vec());
            self.inspections
                .iter()
                .filter(|inspection| paths.contains(&inspection.path))
                .cloned()
                .collect()
        }
    }

    fn process() -> OccupyingProcess {
        OccupyingProcess {
            process_id: 42,
            start_time_ticks: 7,
            app_name: "Contoso.exe".to_string(),
            service_name: None,
            kind: OccupierKind::MainWindow,
            restartable: false,
        }
    }

    fn fs(path: &str) -> LeftoverTarget {
        LeftoverTarget::FileSystem(PathBuf::from(path))
    }

    fn registry() -> LeftoverTarget {
        LeftoverTarget::RegistryKey(RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso",
        ))
    }

    fn classified(
        target: LeftoverTarget,
        class: LeftoverClass,
        source: LeftoverSource,
        reason: LeftoverReason,
    ) -> ClassifiedLeftover {
        ClassifiedLeftover {
            candidate: LeftoverCandidate {
                target,
                source,
                ownership: OwnershipEvidence::RegisteredInstallLocation,
                path_facts: Some(PathFacts::default()),
            },
            classification: class,
            reason,
            observed_size_bytes: None,
        }
    }

    fn preview_session() -> LeftoverPreviewSession {
        let report = LeftoverReport {
            app_id: "registry:hkcu:64:Contoso".to_string(),
            app_name: "Contoso Editor".to_string(),
            items: vec![
                classified(
                    fs(r"C:\Program Files\Contoso"),
                    LeftoverClass::SafeToClean,
                    LeftoverSource::InstallLocation,
                    LeftoverReason::RegisteredInstallLocation,
                ),
                classified(
                    fs(r"C:\Users\Contoso\AppData\Local\Contoso"),
                    LeftoverClass::NeedsReview,
                    LeftoverSource::ApplicationData,
                    LeftoverReason::NameMatchRequiresReview,
                ),
                classified(
                    fs(r"C:\Windows\System32\Contoso"),
                    LeftoverClass::Protected,
                    LeftoverSource::InstallLocation,
                    LeftoverReason::ProtectedSystemDirectory,
                ),
                classified(
                    registry(),
                    LeftoverClass::SafeToClean,
                    LeftoverSource::UninstallRegistryKey,
                    LeftoverReason::RegisteredUninstallKey,
                ),
            ],
            diff: None,
        };
        LeftoverPreviewSession::from_report(&report)
    }

    #[test]
    fn checks_only_valid_unique_filesystem_paths() {
        let targets = vec![
            fs(r"C:\Program Files\Contoso"),
            fs(r"c:\program files\contoso\"),
            fs(r"C:\Program Files\Contoso\..\Other"),
            registry(),
        ];
        let checker = FakeChecker::new(vec![PathInspection::inspected(
            r"C:\Program Files\Contoso",
            vec![process()],
            false,
            None,
        )]);

        let report = check_occupancy_with(&targets, &checker);

        assert_eq!(
            *checker.requests.lock(),
            vec![vec![PathBuf::from(r"C:\Program Files\Contoso")]]
        );
        assert_eq!(report.items.len(), 3);
        let OccupancyState::Occupied { processes, .. } = &report
            .item(&fs(r"C:\Program Files\Contoso"))
            .expect("fs item")
            .state
        else {
            panic!("expected occupied state");
        };
        assert_eq!(processes, &vec![process()]);
        assert_eq!(
            report
                .item(&fs(r"C:\Program Files\Contoso\..\Other"))
                .expect("invalid item")
                .state,
            OccupancyState::Unknown {
                reason: OccupancyUnknownReason::InvalidPath,
            }
        );
        assert_eq!(
            report.item(&registry()).expect("registry item").state,
            OccupancyState::NotApplicable
        );
    }

    #[test]
    fn reports_unknown_when_the_checker_skips_a_path() {
        let checker = FakeChecker::new(Vec::new());
        let report = check_occupancy_with(&[fs(r"C:\Program Files\Contoso")], &checker);
        assert_eq!(
            report.items[0].state,
            OccupancyState::Unknown {
                reason: OccupancyUnknownReason::NotChecked,
            }
        );
    }

    #[test]
    fn checks_only_selected_targets_from_the_preview_session() {
        let mut session = preview_session();
        let review_target = fs(r"C:\Users\Contoso\AppData\Local\Contoso");
        let checker = FakeChecker::new(vec![PathInspection::inspected(
            r"C:\Program Files\Contoso",
            Vec::new(),
            false,
            None,
        )]);

        let report = check_selected_occupancy_with(&session, &checker);
        assert_eq!(
            *checker.requests.lock(),
            vec![vec![PathBuf::from(r"C:\Program Files\Contoso")]]
        );
        assert_eq!(report.items.len(), 2);
        assert_eq!(
            report
                .item(&fs(r"C:\Program Files\Contoso"))
                .expect("safe item")
                .state,
            OccupancyState::Free
        );
        assert_eq!(
            report.item(&registry()).expect("registry item").state,
            OccupancyState::NotApplicable
        );

        session
            .set_selected(&review_target.sort_key(), true)
            .expect("select review item");
        checker.requests.lock().clear();
        let report = check_selected_occupancy_with(&session, &checker);
        assert_eq!(
            *checker.requests.lock(),
            vec![vec![
                PathBuf::from(r"C:\Program Files\Contoso"),
                PathBuf::from(r"C:\Users\Contoso\AppData\Local\Contoso"),
            ]]
        );
        assert_eq!(report.items.len(), 3);
        assert_eq!(
            report.item(&review_target).expect("review item").state,
            OccupancyState::Unknown {
                reason: OccupancyUnknownReason::NotChecked,
            }
        );

        let protected = fs(r"C:\Windows\System32\Contoso");
        assert!(session.set_selected(&protected.sort_key(), true).is_err());
        assert!(report.item(&protected).is_none());

        session.clear_selection();
        checker.requests.lock().clear();
        let empty = check_selected_occupancy_with(&session, &checker);
        assert!(empty.is_empty());
        assert!(checker.requests.lock().is_empty());
    }
}
