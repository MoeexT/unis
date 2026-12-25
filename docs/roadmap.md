# Roadmap

Only work with an agreed direction is listed. Rejected requests are in [wont-do.md](wont-do.md); current scope is in [scope.md](scope.md).

## M0 Process and scaffolding

- [x] Scope, non-goals, architecture, safety boundaries, development and release rules
- [x] Issue forms, PR template, `changes/` conventions
- [x] Cargo workspace (core / platform / app / ui / cli / unis) and a minimal GPUI window
- [x] CI skeleton
- [x] Build and run the minimal window on Windows
- [ ] Release workflow skeleton

## M1 List and uninstall

- [x] Registry enumeration: HKLM/HKCU, 64/32-bit views, WOW6432Node
- [x] MSI product enumeration and deduplication
- [x] List, search, sorting, icons, and details
- [x] Uninstall plan: parse UninstallString / QuietUninstallString / MSI ProductCode
- [x] Uninstall execution: interactive, silent, elevation, exit codes, timeout, progress, and cancel waiting
- [x] CLI: `list` (`--json`, `--all`)
- [x] CLI: `uninstall`
- [x] Interface settings: persisted language, theme, system-item visibility, and column widths

## M2 Leftover scan and backup

- [x] Leftover rules and before/after uninstall snapshots
- [x] Scan leftover files, shortcuts, and registry keys of already-uninstalled apps
- [x] Leftover preview and classification
- [x] Explicit cleanup without a backup (permanent deletion)
- [x] Occupancy detection (Restart Manager)
- [x] Quarantine backup, manifests, and restore
- [x] CLI: `scan`, `restore`

## M3 Delivery

- [x] Portable executable and installer
- [x] Uninstall entry registration and self-uninstall
- [x] Silent install/uninstall/upgrade smoke
- [x] Performance baseline and budgets

## Evaluate later

- AppX/MSIX applications
- ARM64 build and tests
- In-app updates and signing
- Install Tracker
- More interface languages
