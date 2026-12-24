//! Application use cases and ports for unis.
//!
//! The UI and CLI layers call this crate; it coordinates `unis-core` and
//! `unis-platform` without knowing about GPUI or command-line parsing.

pub mod inventory;

pub use inventory::{installed_apps_from_entries, list_installed, list_installed_from};

/// Errors surfaced by application use cases.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error(transparent)]
    Platform(#[from] unis_platform::PlatformError),
}
