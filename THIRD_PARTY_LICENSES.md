# Third-Party Licenses and Notices

unis is licensed under the GNU Affero General Public License v3.0 only (`AGPL-3.0-only`).
The project builds on the following open-source Rust crates and components (each governed by its own license terms):

| Crate / Component | License | Purpose |
| --- | --- | --- |
| `gpui-kit` / `gpui` / `gpui-component` | Apache-2.0 | GPU-accelerated native desktop UI framework and components |
| `windows` / `windows-core` / `windows-sys` | MIT OR Apache-2.0 | Official Microsoft Win32 and WinRT bindings for Rust |
| `clap` | MIT OR Apache-2.0 | Command-line argument parsing |
| `serde` / `serde_json` | MIT OR Apache-2.0 | Serialization for settings, history, manifests, and JSON CLI output |
| `anyhow` / `thiserror` | MIT OR Apache-2.0 | Application and domain error handling |
| `parking_lot` | MIT OR Apache-2.0 | Compact synchronization primitives |
| `ring` / `untrusted` | Apache-2.0 AND ISC / ISC | Ed25519 signature verification for signed update manifests |
| `async-channel` | Apache-2.0 OR MIT | Async event channel between background tasks and UI |
| `image` | MIT OR Apache-2.0 | Icon decoding and PNG baseline rendering |
| `embed-resource` | MIT | Embedding Windows icons and PE `VERSIONINFO` metadata at build time |
| `tempfile` (dev) | MIT OR Apache-2.0 | Sandboxed temporary directories in unit and integration tests |
| `Inno Setup` (installer build tool) | Inno Setup License | Windows installer packaging |

Transitive dependencies are verified in CI via `cargo deny check` (`deny.toml`).
Full dependency license texts can be regenerated with `cargo xtask licenses` (`cargo-about`).
