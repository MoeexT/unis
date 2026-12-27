# Scope and MVP

## Positioning

unis is an open-source Windows uninstall utility for individual users, aiming to replace the paid Uninstall Tool: quickly list installed programs, uninstall reliably, find and clean leftovers, and guarantee data safety with backup/restore.

The project is written in Rust with GPUI, calls Windows native APIs directly, uses no WebView, and collects no telemetry.

## Goals

- Accurately and quickly list installed programs, broadly matching Windows "Settings → Apps"
- Support interactive/silent uninstall for EXE and MSI programs, with correct elevation, exit codes, and timeouts
- Provide leftover scanning and cleanup that is safe by default: preview first, back up first, restorable, with an explicit no-backup permanent mode
- Provide a stable CLI for batch scripts, automation, and testing
- Provide a native GPUI interface usable daily on Windows 10 and Windows 11
- Open source, no accounts, no ads, no telemetry

## Non-goals

Content explicitly not done or not yet done is in [wont-do.md](wont-do.md). Service, driver, and startup management belongs to [Argus](https://github.com/Ray-lea/Argus); this project does not duplicate it.

## Target systems

- Windows 10 1809 (build 17763) and later, Windows 11
- x64 first; ARM64 follows after MVP
- No Windows 7/8 or old Windows Server
- Graphics: devices and drivers supporting DirectX 11
- Regular privileges are enough to list programs; uninstall and cleanup elevate on demand
- Build and test on Windows 11 + MSVC toolchain; WSL2 is only for editing, scripts, and docs

## MVP scope and acceptance

| Capability | MVP content | Acceptance criteria |
| --- | --- | --- |
| Installed list | Registry HKLM/HKCU (64/32-bit views) and MSI products; name, version, publisher, install location, icon, uninstall string, quiet uninstall string, size, install date, source; filter system components and updates; search, sort, icon cache | Differences from "Settings → Apps" are explainable; system components and updates are hidden by default; cold start for 5000 entries is under 1 second (initial baseline, tunable) |
| Uninstall execution | EXE and MSI; interactive/silent; UAC cancellation; exit codes 0/1602/1603/3010/1641; timeout; progress and result | Every exit-code class has tests; cancelling UAC is not reported as success; timeout can terminate or prompt; reboot requirement is explicit |
| Leftover scan | Rule matching + before/after uninstall snapshots; results grouped as safe to clean, needs review, protected; preview; Restart Manager occupancy detection | Zero false deletions on the fixture set; failures report the occupier or reason; protected paths are always rejected |
| Backup and restore | Move files into quarantine, export registry, manifest records original path and hashes; one-click restore; explicit permanent deletion without backup | Cleanup can be fully restored afterwards by default; backup failure aborts deletion; no-backup deletion is opt-in with a clear irreversible warning; restore validates the manifest and asks before overwriting existing targets |
| CLI | `list`, `uninstall`, `scan`, `restore`; `--json`; `--silent`/`--yes`; `--dry-run`; stable exit codes | Output schema and exit codes have contract tests; shares the same use-case layer as the GUI without duplicating logic |
| Interface | GPUI: list, details, search/filter, uninstall confirmation, progress, result, settings | Fully keyboard accessible; no clipping at 100/125/150/200% scale; complete Chinese and English copy |
| Delivery | Portable exe, installer, uninstall entry, self-uninstall | Silent install → verify uninstall entry → silent uninstall smoke flow passes |

## Success criteria

- Can replace Uninstall Tool in daily use
- Listing needs no administrator privileges; only uninstall and cleanup request UAC
- Safe by default: no deletion without preview, backup before delete unless explicitly disabled, protected paths rejected, default cleanup failures reversible
- Scriptable with stable output; no telemetry or ads
- Code, docs, and tests let new contributors or AI agents pick up quickly

## Agreed decisions

- **License**: AGPL-3.0-only, following Argus/Arke ([LICENSE](../LICENSE)).
- **PR policy**: no external PRs before 1.0, Issues only; maintainer PRs follow the template and checklist.
- **Build environment**: Windows 11 + MSVC toolchain; WSL2 only for editing, scripts, and docs.
- **Installer**: Inno Setup 6.7.4 or later (Arke route); default per-user install with optional all-users; silent install/uninstall for testing and updates.
- **Interface languages**: zh-CN and en first; expand pluralization and additional languages before 1.0.
- **Updates and signing**: in-app updates with Minisign verification (plus optional ML-DSA hardening), ARM64 builds, and free open-source Authenticode signing via SignPath Foundation (`SignPath.io`) are planned before 1.0 (see [roadmap.md](roadmap.md)).
- **GUI + CLI entry point**: release builds use the Windows GUI subsystem for `unis.exe` (no console flash) paired with a lightweight `unis.com` console shim (and `AttachConsole` fallback for standalone portable use).
