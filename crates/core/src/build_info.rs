//! Compile-time build metadata exposed to both the GUI About page and CLI diagnostics.

/// Semantic version compiled into this binary.
pub const VERSION: &str = env!("UNIS_VERSION");
/// Release channel (`stable`, `rc`, `nightly`, or `dev`).
pub const CHANNEL: &str = env!("UNIS_BUILD_CHANNEL");
/// Short git commit hash, or empty when built outside a git checkout.
pub const COMMIT: &str = env!("UNIS_BUILD_COMMIT");
/// Target architecture (`x64` or `arm64`).
pub const ARCH: &str = env!("UNIS_BUILD_ARCH");
/// Official GitHub releases repository (`owner/name`).
pub const RELEASES_REPO: &str = env!("UNIS_RELEASES_REPO");
/// Official GitHub repository URL.
pub const REPOSITORY_URL: &str = "https://github.com/MoeexT/unis";
/// Official GitHub Releases URL.
pub const RELEASES_URL: &str = "https://github.com/MoeexT/unis/releases";
/// Official GitHub Issues URL.
pub const ISSUES_URL: &str = "https://github.com/MoeexT/unis/issues";

/// Human-readable version line, e.g. `0.1.0 (e07c9794 · x64)`.
pub fn display_version() -> String {
    if COMMIT.is_empty() {
        format!("{VERSION} ({ARCH})")
    } else {
        format!("{VERSION} ({COMMIT} · {ARCH})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_metadata_is_populated() {
        assert!(!VERSION.is_empty());
        assert!(!CHANNEL.is_empty());
        assert!(!ARCH.is_empty());
        assert!(display_version().contains(VERSION));
    }
}
