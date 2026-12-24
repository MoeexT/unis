//! Domain types and pure logic for unis.
//!
//! This crate does not depend on GPUI, Win32 or the rest of the workspace.

pub mod model;
pub mod uninstall;

pub use model::{AppSource, InstalledApp, RegistryHive, RegistryView};
pub use uninstall::{
    MsiAction, UninstallCommand, is_product_code, parse as parse_uninstall_string,
};
