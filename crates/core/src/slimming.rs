//! In-place cache slimming and opt-in app configuration reset (without uninstalling).
//!
//! Strictly classifies candidate paths using [`classify_semantic_path`]:
//! - `CacheOrTemp` and `LogsOrDumps` are eligible for default cache slimming.
//! - `Config` is eligible ONLY when `include_config` is explicitly enabled.
//! - `UserDataOrSaves` is NEVER selected or pre-checked for slimming!
//! - Hard-forbidden OS structural roots are unconditionally rejected.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{
    LeftoverTarget, SemanticCategory, SystemLocations, classify_semantic_path,
    is_hard_forbidden_path,
};

/// One discovered directory or file candidate for in-place app slimming / reset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlimmingCandidate {
    pub path: String,
    pub category: SemanticCategory,
    pub size_bytes: u64,
    pub selected: bool,
    pub blocked_reason: Option<String>,
}

/// Planned in-place slimming / config-reset summary for an installed application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlimmingPlan {
    pub app_id: String,
    pub app_name: String,
    pub include_config: bool,
    pub backup_by_default: bool,
    pub items: Vec<SlimmingCandidate>,
    pub protected_user_data_skipped: usize,
}

impl SlimmingPlan {
    /// Total estimated bytes of currently selected slimming candidates.
    pub fn selected_bytes(&self) -> u64 {
        self.items
            .iter()
            .filter(|i| i.selected)
            .map(|i| i.size_bytes)
            .sum()
    }

    /// Filesystem targets corresponding to selected slimming items (for quarantine backup / cleanup).
    pub fn selected_targets(&self) -> Vec<LeftoverTarget> {
        self.items
            .iter()
            .filter(|i| i.selected)
            .map(|i| LeftoverTarget::FileSystem(i.path.clone().into()))
            .collect()
    }
}

/// Build an in-place slimming / reset plan from discovered app-associated `(path, size_bytes)` pairs.
///
/// Never selects `UserDataOrSaves` or hard-protected OS roots.
pub fn build_slimming_plan(
    app_id: &str,
    app_name: &str,
    discovered: &[(String, u64)],
    include_config: bool,
) -> SlimmingPlan {
    let mut items = Vec::new();
    let mut protected_user_data_skipped = 0usize;

    let locations = SystemLocations {
        windows_dir: Some(PathBuf::from(r"C:\Windows")),
        program_files: Some(PathBuf::from(r"C:\Program Files")),
        program_files_x86: Some(PathBuf::from(r"C:\Program Files (x86)")),
        program_data: Some(PathBuf::from(r"C:\ProgramData")),
        ..SystemLocations::default()
    };

    for (path, size_bytes) in discovered {
        let p = Path::new(path);
        if is_hard_forbidden_path(p, &locations) {
            continue;
        }
        let category = classify_semantic_path(p);
        match category {
            SemanticCategory::CacheOrTemp | SemanticCategory::LogsOrDumps => {
                items.push(SlimmingCandidate {
                    path: path.clone(),
                    category,
                    size_bytes: *size_bytes,
                    selected: true,
                    blocked_reason: None,
                });
            }
            SemanticCategory::Config => {
                items.push(SlimmingCandidate {
                    path: path.clone(),
                    category,
                    size_bytes: *size_bytes,
                    selected: include_config,
                    blocked_reason: None,
                });
            }
            SemanticCategory::UserDataOrSaves => {
                protected_user_data_skipped += 1;
                items.push(SlimmingCandidate {
                    path: path.clone(),
                    category,
                    size_bytes: *size_bytes,
                    selected: false,
                    blocked_reason: Some(
                        "Suspected user data or saves are never selected for in-place slimming."
                            .to_string(),
                    ),
                });
            }
            SemanticCategory::ProgramBinary
            | SemanticCategory::SystemIntegration
            | SemanticCategory::Other => {
                // Core program binaries and unclassified assets are never touched by in-place slimming.
            }
        }
    }

    SlimmingPlan {
        app_id: app_id.to_string(),
        app_name: app_name.to_string(),
        include_config,
        backup_by_default: true,
        items,
        protected_user_data_skipped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slimming_selects_caches_and_logs_protects_saves_and_gates_config() {
        let discovered = vec![
            (
                r"C:\Users\Contoso\AppData\Local\Studio\Cache".to_string(),
                4096,
            ),
            (
                r"C:\Users\Contoso\AppData\Local\Studio\Logs".to_string(),
                1024,
            ),
            (
                r"C:\Users\Contoso\AppData\Roaming\Studio\settings.json".to_string(),
                512,
            ),
            (
                r"C:\Users\Contoso\AppData\Roaming\Studio\Saves\slot1.sav".to_string(),
                8192,
            ),
            (r"C:\Windows\System32".to_string(), 99999),
        ];

        let cache_only = build_slimming_plan("contoso", "Contoso Studio", &discovered, false);
        assert!(cache_only.backup_by_default);
        assert_eq!(cache_only.protected_user_data_skipped, 1);
        assert_eq!(cache_only.selected_bytes(), 4096 + 1024);
        assert_eq!(cache_only.selected_targets().len(), 2);

        let with_config = build_slimming_plan("contoso", "Contoso Studio", &discovered, true);
        assert_eq!(with_config.selected_bytes(), 4096 + 1024 + 512);
        // UserDataOrSaves is STILL never selected even with include_config = true!
        assert!(
            with_config
                .items
                .iter()
                .filter(|i| i.category == SemanticCategory::UserDataOrSaves)
                .all(|i| !i.selected)
        );
    }
}
