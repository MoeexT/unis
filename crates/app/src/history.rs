//! Application use cases for the local operation timeline.

use std::path::Path;

use parking_lot::Mutex;
use unis_core::{HistoryKind, InstalledApp, OperationHistory};
use unis_platform::{
    FileHistoryStore, HistoryStore, InstallationProbe, WindowsInstallationProbe,
    local_utc_offset_seconds, unix_now,
};

use crate::{AppError, list_installed};

static HISTORY_LOCK: Mutex<()> = Mutex::new(());

fn lock_history() -> parking_lot::MutexGuard<'static, ()> {
    HISTORY_LOCK.lock()
}

/// Timeline plus the local-clock facts needed to display it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRefresh {
    pub history: OperationHistory,
    /// Offset of local time from UTC in seconds at load time.
    pub utc_offset_seconds: i64,
    /// Number of reboot-pending entries that were rechecked during this load.
    pub rechecked: usize,
}

/// Load the timeline without rechecking pending operations.
pub fn load_history() -> Result<OperationHistory, AppError> {
    let store = FileHistoryStore::standard()?;
    load_history_with(&store)
}

/// Load the timeline from an injected store.
pub fn load_history_with(
    store: &(impl HistoryStore + ?Sized),
) -> Result<OperationHistory, AppError> {
    Ok(store.load()?.normalized())
}

/// Persist the timeline to the standard location.
pub fn save_history(history: &OperationHistory) -> Result<(), AppError> {
    let _guard = lock_history();
    let store = FileHistoryStore::standard()?;
    save_history_with(&store, history)
}

/// Persist the timeline to an injected store.
pub fn save_history_with(
    store: &(impl HistoryStore + ?Sized),
    history: &OperationHistory,
) -> Result<(), AppError> {
    Ok(store.save(history)?)
}

/// Load the timeline and recheck entries that were waiting for a reboot.
pub fn load_history_and_recheck() -> Result<HistoryRefresh, AppError> {
    let _guard = lock_history();
    let store = FileHistoryStore::standard()?;
    load_history_and_recheck_with(&store, list_installed(), &WindowsInstallationProbe)
}

/// Load the timeline with injected observations, persisting any recheck.
///
/// A failed save does not discard the refreshed timeline: the next launch
/// will simply recheck the same entries again.
pub fn load_history_and_recheck_with(
    store: &(impl HistoryStore + ?Sized),
    remaining: Result<Vec<InstalledApp>, AppError>,
    probe: &(impl InstallationProbe + ?Sized),
) -> Result<HistoryRefresh, AppError> {
    let mut history = store.load()?.normalized();
    let rechecked = if history.has_reboot_pending() {
        recheck_pending(&mut history, remaining.ok().as_deref(), probe, unix_now())
    } else {
        0
    };
    if rechecked > 0 {
        let _ = store.save(&history);
    }
    Ok(HistoryRefresh {
        history,
        utc_offset_seconds: local_utc_offset_seconds(),
        rechecked,
    })
}

/// Re-observe every reboot-pending entry and update it in place.
///
/// Returns how many entries were updated.
pub fn recheck_pending(
    history: &mut OperationHistory,
    remaining: Option<&[InstalledApp]>,
    probe: &(impl InstallationProbe + ?Sized),
    now: u64,
) -> usize {
    let pending = history.pending_rechecks();
    let mut rechecked = 0;
    for entry in pending {
        let installation_present = entry
            .install_location
            .as_deref()
            .and_then(|path| probe.exists(Path::new(path)).ok());
        if history.apply_recheck(&entry.entry_id, now, remaining, installation_present) {
            rechecked += 1;
        }
    }
    rechecked
}

/// Append an outcome to the timeline using the current time.
pub fn record_history(kind: HistoryKind) -> Result<OperationHistory, AppError> {
    let _guard = lock_history();
    let store = FileHistoryStore::standard()?;
    record_history_with(&store, kind, unix_now())
}

/// Append an outcome and return the refreshed timeline in one serialized step.
pub fn record_history_and_refresh(kind: HistoryKind) -> Result<HistoryRefresh, AppError> {
    let _guard = lock_history();
    let store = FileHistoryStore::standard()?;
    let mut history = store.load()?.normalized();
    history.push(unix_now(), kind);
    store.save(&history)?;
    Ok(HistoryRefresh {
        history,
        utc_offset_seconds: local_utc_offset_seconds(),
        rechecked: 0,
    })
}

/// Append an outcome to an injected store's timeline.
pub fn record_history_with(
    store: &(impl HistoryStore + ?Sized),
    kind: HistoryKind,
    now: u64,
) -> Result<OperationHistory, AppError> {
    let mut history = store.load()?.normalized();
    history.push(now, kind);
    store.save(&history)?;
    Ok(history)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use unis_core::{
        AppSource, ExitOutcome, InstallScope, RegistryHive, RegistryView, RemovalState,
        UninstallMode, UninstallReceipt, UninstallResult,
    };
    use unis_platform::PlatformError;

    use super::*;

    #[derive(Default)]
    struct MemoryStore {
        saved: Mutex<Vec<OperationHistory>>,
        stored: Mutex<OperationHistory>,
    }

    impl HistoryStore for MemoryStore {
        fn load(&self) -> Result<OperationHistory, PlatformError> {
            Ok(self.stored.lock().clone())
        }

        fn save(&self, history: &OperationHistory) -> Result<(), PlatformError> {
            self.saved.lock().push(history.clone());
            *self.stored.lock() = history.clone();
            Ok(())
        }
    }

    struct Probe(Option<bool>);

    impl InstallationProbe for Probe {
        fn exists(&self, _path: &Path) -> Result<bool, PlatformError> {
            self.0.ok_or(PlatformError::VerificationIo)
        }
    }

    fn app(id: &str) -> InstalledApp {
        InstalledApp {
            id: id.to_string(),
            name: "Contoso Editor".to_string(),
            version: None,
            publisher: None,
            install_location: Some(r"C:\Program Files\Contoso".into()),
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            install_scope: InstallScope::CurrentUser,
            system_component: false,
            is_update: false,
        }
    }

    fn reboot_pending(id: &str) -> HistoryKind {
        let app = app(id);
        let result = UninstallResult {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            mode: UninstallMode::Silent,
            outcome: ExitOutcome::SuccessRebootRequired,
            exit_code: Some(3010),
            elevated: false,
            process_left_running: false,
        };
        let receipt = UninstallReceipt::after_vendor(&app, &result, Some(&[]), Some(false));
        HistoryKind::Uninstall {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            receipt: Some(receipt),
            error: None,
            rechecked_at: None,
        }
    }

    #[test]
    fn load_rechecks_pending_removals_and_persists_them() {
        let store = MemoryStore::default();
        record_history_with(&store, reboot_pending("registry:hkcu:64:Contoso"), 100)
            .expect("seed history");

        let refresh = load_history_and_recheck_with(
            &store,
            Ok(vec![app("registry:hkcu:64:Other")]),
            &Probe(Some(false)),
        )
        .expect("refresh");
        assert_eq!(refresh.rechecked, 1);
        assert!(!refresh.history.has_reboot_pending());
        let HistoryKind::Uninstall {
            receipt: Some(receipt),
            rechecked_at,
            ..
        } = &refresh.history.entries[0].kind
        else {
            panic!("expected uninstall entry");
        };
        assert_eq!(receipt.verification.state, RemovalState::ConfirmedRemoved);
        assert!(rechecked_at.is_some());
        assert_eq!(store.saved.lock().len(), 2);

        let again = load_history_and_recheck_with(
            &store,
            Ok(vec![app("registry:hkcu:64:Other")]),
            &Probe(Some(false)),
        )
        .expect("second refresh");
        assert_eq!(again.rechecked, 0);
    }

    #[test]
    fn load_keeps_reboot_pending_when_the_app_is_still_registered() {
        let store = MemoryStore::default();
        let id = "registry:hkcu:64:Contoso";
        record_history_with(&store, reboot_pending(id), 100).expect("seed history");

        let refresh = load_history_and_recheck_with(&store, Ok(vec![app(id)]), &Probe(Some(true)))
            .expect("refresh");
        assert_eq!(refresh.rechecked, 1);
        let HistoryKind::Uninstall {
            receipt: Some(receipt),
            ..
        } = &refresh.history.entries[0].kind
        else {
            panic!("expected uninstall entry");
        };
        assert_eq!(receipt.verification.state, RemovalState::StillPresent);
        assert!(!refresh.history.has_reboot_pending());
    }

    #[test]
    fn load_records_unknown_when_inventory_and_probe_fail() {
        let store = MemoryStore::default();
        record_history_with(&store, reboot_pending("registry:hkcu:64:Contoso"), 100)
            .expect("seed history");
        let refresh = load_history_and_recheck_with(
            &store,
            Err(AppError::TargetNotFound("inventory".to_string())),
            &Probe(None),
        )
        .expect("refresh");
        let HistoryKind::Uninstall {
            receipt: Some(receipt),
            ..
        } = &refresh.history.entries[0].kind
        else {
            panic!("expected uninstall entry");
        };
        assert_eq!(receipt.verification.state, RemovalState::Unknown);
    }

    #[test]
    fn record_keeps_newest_entries_and_bounds_the_timeline() {
        let store = MemoryStore::default();
        for index in 0..3 {
            record_history_with(
                &store,
                HistoryKind::Restore {
                    backup_id: "1700000000-contoso".to_string(),
                    restored_targets: 1,
                    overwritten_targets: 0,
                    selected: false,
                },
                1_700_000_000 + index,
            )
            .expect("record");
        }
        let history = load_history_with(&store).expect("load");
        assert_eq!(history.entries.len(), 3);
        assert_eq!(history.entries[0].timestamp, 1_700_000_002);
    }
}
