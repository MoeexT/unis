//! Semantic leftover classification and true disk footprint breakdown.
//!
//! Uses only path and filename heuristics — never reads user file contents.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::LeftoverTarget;

/// Semantic role inferred from a leftover path or registry target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SemanticCategory {
    /// Likely user documents, saves, vaults, or databases — NEVER auto-selected.
    UserDataOrSaves,
    /// Configuration files or preferences.
    Config,
    /// Disposable caches, GPU/shader caches, or temporary directories.
    CacheOrTemp,
    /// Diagnostic logs or crash dumps.
    LogsOrDumps,
    /// Executable binaries or install-folder program assets.
    ProgramBinary,
    /// Registry keys, shortcuts, services, startup entries, or scheduled tasks.
    SystemIntegration,
    /// Uncategorized filesystem target.
    Other,
}

impl SemanticCategory {
    /// Whether this semantic category is eligible for automatic selection or one-click slimming.
    pub fn is_disposable_cache_or_log(self) -> bool {
        matches!(self, Self::CacheOrTemp | Self::LogsOrDumps)
    }

    /// User data / saves are NEVER auto-selected even when owned by an uninstalled app.
    pub fn blocks_auto_select(self) -> bool {
        matches!(self, Self::UserDataOrSaves)
    }
}

/// Read-only storage breakdown for one installed application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DiskFootprintBreakdown {
    pub program_bytes: u64,
    pub user_data_bytes: u64,
    pub cache_and_logs_bytes: u64,
    pub other_bytes: u64,
}

impl DiskFootprintBreakdown {
    pub fn total_bytes(&self) -> u64 {
        self.program_bytes
            .saturating_add(self.user_data_bytes)
            .saturating_add(self.cache_and_logs_bytes)
            .saturating_add(self.other_bytes)
    }

    pub fn add_categorized(&mut self, category: SemanticCategory, bytes: u64) {
        match category {
            SemanticCategory::ProgramBinary => {
                self.program_bytes = self.program_bytes.saturating_add(bytes);
            }
            SemanticCategory::UserDataOrSaves | SemanticCategory::Config => {
                self.user_data_bytes = self.user_data_bytes.saturating_add(bytes);
            }
            SemanticCategory::CacheOrTemp | SemanticCategory::LogsOrDumps => {
                self.cache_and_logs_bytes = self.cache_and_logs_bytes.saturating_add(bytes);
            }
            SemanticCategory::SystemIntegration | SemanticCategory::Other => {
                self.other_bytes = self.other_bytes.saturating_add(bytes);
            }
        }
    }
}

/// Classify a leftover target semantically from its path/name alone (no file content reads).
pub fn classify_semantic_target(target: &LeftoverTarget) -> SemanticCategory {
    match target {
        LeftoverTarget::FileSystem(path) => classify_semantic_path(path),
        LeftoverTarget::RegistryKey(_) | LeftoverTarget::RegistryValue { .. } => {
            SemanticCategory::SystemIntegration
        }
    }
}

/// Classify a filesystem path semantically using directory segments and file extension.
pub fn classify_semantic_path(path: &Path) -> SemanticCategory {
    let raw = path.to_string_lossy().to_ascii_lowercase();
    let segments: Vec<&str> = raw.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);

    // 1. Shortcuts are system integration.
    if ext.as_deref() == Some("lnk") {
        return SemanticCategory::SystemIntegration;
    }

    // 2. User data / saves take top priority so we NEVER accidentally mark saves as disposable!
    let save_segments = [
        "saved games",
        "saves",
        "savedata",
        "savegames",
        "save",
        "documents",
        "projects",
        "workspace",
        "workspaces",
        "vault",
        "vaults",
        "profiles",
        "userdata",
        "user data",
        "backups",
    ];
    if segments.iter().any(|seg| save_segments.contains(seg))
        || matches!(
            ext.as_deref(),
            Some("sav" | "save" | "sqlite" | "sqlite3" | "db" | "kdbx" | "docx" | "xlsx")
        )
    {
        // Note: `User Data\...\Cache` or `User Data\...\Code Cache` is still Cache!
        if !has_cache_or_log_tail(&segments, ext.as_deref()) {
            return SemanticCategory::UserDataOrSaves;
        }
    }

    // 3. Caches & Temp
    if has_cache_segment(&segments) || matches!(ext.as_deref(), Some("tmp" | "cache")) {
        return SemanticCategory::CacheOrTemp;
    }

    // 4. Logs & Crash Dumps
    if has_log_segment(&segments) || matches!(ext.as_deref(), Some("log" | "dmp" | "mdmp")) {
        return SemanticCategory::LogsOrDumps;
    }

    // 5. Config / Preferences
    if segments.iter().any(|seg| {
        matches!(
            *seg,
            "config" | "configs" | "settings" | "preferences" | "conf"
        )
    }) || matches!(
        ext.as_deref(),
        Some("ini" | "cfg" | "conf" | "toml" | "yaml" | "yml" | "json")
    ) {
        return SemanticCategory::Config;
    }

    // 6. Program Files / binaries
    if segments.iter().any(|seg| {
        matches!(
            *seg,
            "program files" | "program files (x86)" | "bin" | "lib"
        )
    }) || matches!(ext.as_deref(), Some("exe" | "dll" | "sys" | "msi"))
    {
        return SemanticCategory::ProgramBinary;
    }

    SemanticCategory::Other
}

fn has_cache_segment(segments: &[&str]) -> bool {
    segments.iter().any(|seg| {
        matches!(
            *seg,
            "cache"
                | "caches"
                | "code cache"
                | "gpucache"
                | "dawncache"
                | "shadercache"
                | "shader_cache"
                | "webcache"
                | "temp"
                | "tmp"
                | "thumbnails"
                | "blob_storage"
                | "service worker"
        )
    })
}

fn has_log_segment(segments: &[&str]) -> bool {
    segments.iter().any(|seg| {
        matches!(
            *seg,
            "logs" | "log" | "crashdumps" | "crashpad" | "dumps" | "minidumps" | "diagnostics"
        )
    })
}

fn has_cache_or_log_tail(segments: &[&str], ext: Option<&str>) -> bool {
    has_cache_segment(segments)
        || has_log_segment(segments)
        || matches!(ext, Some("tmp" | "cache" | "log" | "dmp" | "mdmp"))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn distinguishes_user_saves_from_caches_and_logs() {
        assert_eq!(
            classify_semantic_path(Path::new(r"C:\Users\Contoso\Saved Games\Quest\slot1.sav")),
            SemanticCategory::UserDataOrSaves
        );
        assert!(SemanticCategory::UserDataOrSaves.blocks_auto_select());

        assert_eq!(
            classify_semantic_path(Path::new(
                r"C:\Users\Contoso\AppData\Local\Contoso\User Data\Default\GPUCache"
            )),
            SemanticCategory::CacheOrTemp
        );
        assert!(SemanticCategory::CacheOrTemp.is_disposable_cache_or_log());

        assert_eq!(
            classify_semantic_path(Path::new(
                r"C:\Users\Contoso\AppData\Local\Contoso\CrashDumps\crash.dmp"
            )),
            SemanticCategory::LogsOrDumps
        );

        assert_eq!(
            classify_semantic_path(Path::new(
                r"C:\Users\Contoso\AppData\Roaming\Contoso\settings.json"
            )),
            SemanticCategory::Config
        );

        assert_eq!(
            classify_semantic_path(Path::new(r"C:\Program Files\Contoso\app.exe")),
            SemanticCategory::ProgramBinary
        );
    }

    #[test]
    fn disk_footprint_breakdown_totals_categories_cleanly() {
        let mut bd = DiskFootprintBreakdown::default();
        bd.add_categorized(SemanticCategory::ProgramBinary, 100);
        bd.add_categorized(SemanticCategory::UserDataOrSaves, 40);
        bd.add_categorized(SemanticCategory::Config, 10);
        bd.add_categorized(SemanticCategory::CacheOrTemp, 25);
        bd.add_categorized(SemanticCategory::LogsOrDumps, 5);
        assert_eq!(bd.program_bytes, 100);
        assert_eq!(bd.user_data_bytes, 50);
        assert_eq!(bd.cache_and_logs_bytes, 30);
        assert_eq!(bd.total_bytes(), 180);
        assert_eq!(
            classify_semantic_target(&LeftoverTarget::FileSystem(PathBuf::from(
                r"C:\Users\Contoso\Desktop\Contoso.lnk"
            ))),
            SemanticCategory::SystemIntegration
        );
    }
}
