<p align="center">
  <img src="assets/unis.svg" width="76" height="76" alt="unis logo" />
</p>

<h1 align="center">unis</h1>

<p align="center">
  <strong>Open-source native Windows uninstall utility · Rust + GPUI · Zero WebView · Zero telemetry</strong><br />
  English | <a href="README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <img src="docs/screenshots/appearance-motion/appearance-inventory-en-dark.png" width="48%" alt="unis dark interface" />
  <img src="docs/screenshots/appearance-motion/appearance-inventory-zh-light.png" width="48%" alt="unis light interface" />
</p>

---

## Why unis?

| Capability | Windows Settings | unis |
| --- | --- | --- |
| Native fast UI without WebView/Electron | UWP/WinUI | Pure Rust + GPUI (hardware-accelerated with automatic WARP fallback) |
| Post-uninstall leftover preview & before/after diff | No | Yes (files, shortcuts, registry, associations, COM, services, startup, tasks) |
| Backup-first quarantine & selective restore | No | Default ON — inspect & restore individual targets anytime |
| Popup / shortcut / file ownership locator | No | Crosshair window picker + drag-and-drop `.lnk`/`.exe` + association scan |
| Batch sequential uninstall & cohort bundle hints | No | Yes — non-blocking `TaskBoard` queue + publisher/timestamp cohort clues |
| True disk footprint breakdown | Approximate registry size | Real background calculation split across Program Files, User Data, and Caches |
| Store / MSIX packages | Built-in | Dedicated tab; Settings handoff by default + opt-in verified in-app removal |
| Scriptable CLI + read-only local MCP | No | `unis.com` console shim (`list`, `info`, `uninstall`, `scan`, `restore`, `history`, `owner`, `update`, `mcp`) |
| Telemetry / ads / bundled services | Diagnostics | **Zero telemetry**, no resident service, runs unprivileged until needed |

## Download & Verify

Download **only** from official GitHub Releases ([github.com/MoeexT/unis/releases](https://github.com/MoeexT/unis/releases)), WinGet, or Scoop:

| Format | Architecture | Notes |
| --- | --- | --- |
| **Installer** (`unis-x64-setup.exe` / `unis-arm64-setup.exe`) | Windows 10 1809+ / 11 (x64 & ARM64) | Per-user default (no UAC), includes `unis.com` CLI shim & optional PATH task |
| **Portable** (`unis-x64.exe` / `unis-arm64.exe`) | Windows 10 1809+ / 11 (x64 & ARM64) | Single standalone binary with `AttachConsole` fallback |
| **WinGet** | x64 & ARM64 | `winget install MoeexT.unis` |
| **Scoop** | x64 & ARM64 | `scoop install packaging/scoop/unis.json` |

Verify downloads with `SHA256SUMS.txt` or `gh attestation verify .\unis-<version>-x64.exe -R MoeexT/unis`. See [SECURITY.md](SECURITY.md) and [PRIVACY.md](PRIVACY.md).

## Key Capabilities

- **Installed inventory & intelligence**: Registry (HKLM/HKCU, 64/32-bit), MSI, Store/MSIX, and bounded external ecosystems (Scoop, WinGet portable, Steam, Epic); quick filter chips, customizable columns, Authenticode signature status, broken-entry detection, real disk footprint breakdown, install-cohort bundle clues, and zero-daemon re-appearance alerts.
- **Tiered safety model**: Hard OS structural protections (drive roots, `%SystemRoot%`, `System32`/`SysWOW64`, `Program Files` root, user profile roots, and junction/symlink traversal) can **never** be bypassed. Informed users can explicitly unlock system components, non-allow-listed custom paths, locking-process termination, or in-app AppX removal in **Settings → Safety & advanced** behind prominent danger confirmations.
- **Quarantine backup & operation history**: Leftover cleanup backs up files and registry keys to `%LOCALAPPDATA%\unis\backups\` by default with full or per-item restore, age/size retention reminders, and restart-pending rechecks in **History**.
- **Desktop ergonomics & observability**: Single-instance window coordination, persisted window bounds across DPI changes, left-rail L1/L2/L3 Settings with live search, right-click context menus, CSV/JSON export, optional Explorer `"Locate with unis"` menu, rotated redacted local logs, panic/SEH crash capture, in-app scrubbed **"Report a problem"** diagnostic composer, and cryptographically verified updates (Minisign Ed25519 + anti-downgrade + atomic rollback).
- **CLI & read-only local MCP**: Synchronous console CLI (`unis list`, `info`, `ecosystems`, `exclusions`, `uninstall`, `scan`, `restore`, `history`, `owner`, `update`, `--uninstall`) plus an on-demand stdio read-only MCP server (`unis mcp`) for local AI assistants.

## User Documentation

- [Quick Start Guide](docs/quick-start.md)
- [Frequently Asked Questions (EN)](docs/faq.md) | [常见问题 (中文)](docs/faq.zh-CN.md)
- [Keyboard Shortcuts Reference](docs/keyboard.md)
- [Security & Download Verification](SECURITY.md)
- [Privacy Policy](PRIVACY.md)

## Engineering Documentation

- [Scope](docs/scope.md) · [Roadmap](docs/roadmap.md) · [Out of Scope](docs/wont-do.md)
- [Architecture](docs/architecture.md) · [Safety Boundaries](docs/safety.md) · [UI Design](docs/design.md)
- [Development](docs/development.md) · [Releasing](docs/releasing.md) · [Contributing](CONTRIBUTING.md)

## Quick Development Check

```powershell
cargo xtask check
```

## License

[GNU Affero General Public License v3.0 only](LICENSE) (`AGPL-3.0-only`). Third-party notices are in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
