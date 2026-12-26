# Changelog

All notable user-visible changes to unis, assembled from `changes/` at release time. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

No unreleased changes.

## [0.1.0] - 2026-12-26

First public release.

### Added

- `unis list` for installed programs, with `--json` machine-readable output and `--all` for system components and updates; Windows Installer products are merged with uninstall registry entries so each MSI appears once and an MSI without a registry uninstall entry still has an uninstall plan.
- Native installed-app list with Windows icons, search, sorting, Chinese and English interface, system-component/update visibility, and details for version, size, install date, install location, and uninstall commands; command and path details wrap fully and can be copied.
- Store and MSIX apps appear on their own **Store apps** tab beside **Software**, which lists desktop apps only. Frameworks, resource packages, bundle packages, and system-signed packages are filtered out. These apps are managed in Windows Settings: **Manage in Settings** and `unis uninstall` point there instead of removing a package in unis.
- `unis uninstall` can preview and execute interactive or silent uninstalls with `--silent`, `--yes`, and `--dry-run`; machine-scope programs request administrator rights on demand; outcomes distinguish success, reboot required, user cancellation, timeout, and failure with stable exit codes.
- Guided complete uninstall in the GUI: explain what the vendor uninstaller and unis each do, choose interactive or silent mode, show the actual command and elevation need, open the cleanup review after a successful uninstall, and require confirmation before cleaning.
- Uninstall receipts verify whether the app registration and install folder were removed, remain, need a restart, or could not be checked; they record quarantine backups, permanently deleted leftovers, and changes unis cannot roll back.
- Read-only pre-uninstall snapshots and post-uninstall comparison summaries; the GUI shows uninstall stages and the process PID, waiting can be cancelled without terminating the uninstaller or claiming a rollback, and `unis uninstall` lists leftovers without cleaning them automatically.
- Leftover preview groups results into recommended, needs-your-decision, and untouched groups, names the inferred app, and explains ownership evidence, impact, source, reason, and size. Safe-to-clean items are selected by default, review items are not, and protected items cannot be selected.
- Quarantine backup and restore move selected files and registry entries into quarantine with a checksum manifest. Backups can be restored after confirming conflicts, deleted only after confirmation, and damaged or tampered backups are hidden and refused.
- `unis scan` finds leftovers by app name or ID with `--include-review`, `--dry-run`, `--yes`, `--json`, occupancy checks, and quarantine backup before cleanup; `unis restore <backup id>` supports `--overwrite`, `--dry-run`, and `--json`.
- Scan software that is already uninstalled for leftover files, shortcuts, registry keys and values, file associations, COM registrations, services, startup entries, and scheduled tasks. Name matches always require review before cleanup.
- **Scan this PC** and `unis scan --global` find orphaned folders and uninstall registry entries, plus matching files, shortcuts, registry entries, services, startup entries, file associations, COM registrations, and scheduled tasks; every global result needs review and none is selected by default. Scans stay in the main workspace with phase, location, and item progress, can be cancelled without saving partial results, keep the previous review usable, and support cached **View last results** and **Rescan**. Large reviews use a virtual list.
- Permanent cleanup without a backup after explicit confirmation in the app or `--no-backup` in the CLI; backup remains enabled by default.
- Operation history for uninstall, cleanup, and restore outcomes in the **History** page and `unis history`, including rechecking restart-pending uninstalls and restoring a cleanup in full or by selected targets.
- **Find owner** and `unis owner` for files, folders, and open windows, with ranked matches and ownership evidence; a match opens that app's uninstall confirmation, and an unowned item can be reviewed as an orphan candidate with the leftover scan.
- Persistent settings for language, theme, system-component/update visibility, and list column widths, plus a top-level Settings page with Theme & colors, Window, and Motion sections. Theme, base-tone, accent, material, and motion previews apply immediately, remain accessible in light, dark, high contrast, Chinese, English, and 100–200% scale, and reset without losing language or column widths.
- Keyboard support: Delete opens uninstall confirmation, Esc closes dialogs or returns from cleanup confirmation to the leftover preview, and modal focus stays inside the active dialog.
- Scrollbars for details, dialog bodies, and leftover previews; compact details layout; column headers toggle directly between descending and ascending; dialog and page transitions respect reduced motion and wheel scrolling uses a bounded critically damped glide.
- **Updates** renamed to **Updates & patches** (Chinese: 更新与补丁) to describe the installed update, hotfix, and security entries it lists.
- A single-file portable executable and an Inno Setup 6.7.4+ installer with per-user default install, optional all-users install, silent install, `/LAUNCH`, SHA-256 checksums, startup shortcut option, and an uninstall entry. Installed builds clean unis-owned settings, cache, logs, IPC, and history while preserving quarantine backups; `unis --uninstall` supports `--dry-run`, `--yes`, `--json`, and `--quiet`.

### Fixed

- Narrow windows scale all five installed-list columns proportionally so none are clipped, and widening the window restores the original column widths.
- Dragging a column divider resizes both adjacent columns while the pointer is down, stops at minimum and maximum widths, keeps unrelated columns in place, and survives interface language and display-scale changes; the Size column stays left-aligned.
- Cleaning leftovers refreshes the scan first so items already removed by the uninstaller or another program disappear instead of causing missing-file errors. Choices for remaining items are kept, an empty result creates no backup, and targets that vanish after confirmation are skipped.
- The main window remains draggable by its title bar while an uninstall, cleanup, or other dialog is open; title-bar language, theme, and settings buttons stay inactive until the dialog closes.
