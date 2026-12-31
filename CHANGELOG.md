# Changelog

All notable user-visible changes to unis, assembled from `changes/` at release time. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.3.0] - 2026-12-31

### Added

- Operation History now summarizes total, uninstall, cleanup, and restore counts, presents each record with a tone-tinted icon tile and clearer hierarchy, labels restore records **Restored from backup**, uses consistent filled notice bands, and fades the timeline in according to the motion setting.
- The installed-app quick-filter bar no longer shows a permanent **All** chip; clicking the active filter chip toggles it off, and a contextual **Clear filter** action appears while a quick filter is active. A quick-filter-only empty state explains that no apps match the active filter and clears only the filter, while a search empty state keeps its own wording and clear-search action.
- Cleanup scan results are grouped into collapsible sections for leftover items, broken references, and shared runtimes. Leftovers are grouped by classification, app, and file or registry kind and start with every app group collapsed so the app list is shown first; clicking a group header smoothly collapses or expands its rows, section and app headers stay pinned at the top of the list while scrolling and are pushed out by the next group, and skipped broken references start collapsed. When a leftover result has only one decision section, its redundant section header is removed and a global **Select all** checkbox appears in the selection bar.
- Cleanup group headers now include a tri-state select-all checkbox that selects or clears only cleanable items in that group without collapsing it, and broken-reference groups add a **Clean this group** action that opens the existing backup or permanent-delete confirmation for the group's actionable items.

### Changed

- The Cleanup leftovers workspace now keeps the exact-name field collapsed behind an **Exact-name scan** header toggle (Ctrl+F reveals it) and no longer shows the verbose notice above PC-wide results; the scan scope is explained in the **Scan this PC** hint.
- The embedded leftover workspace now uses a slimmer fixed header area and denser single-line app and kind headers, so more of the scan result is visible at once.
- Broken-reference sweeps and shared-runtime analysis now report progress in the bottom task dock and can be cancelled: broken references show the current phase with an indeterminate bar plus checked and found counts, while shared runtimes show analyzed apps out of the total, files scanned, and the current app in details. Cancelling either keeps the previous results and offers retry from the outcome.
- Broken-reference rows now vertically center their checkbox, two-line target and single-line source against a separated action group, and the cleanup confirmation dialog uses a padded scrollable body, lists target kind, path and source, and puts the backup checkbox with its hint in a dedicated panel.
- The Cleanup workspace now shows complete tool explanations without truncation and states the current three-level, 96-file shared-runtime scan scope accurately.
- Custom accent and base colors now use compact labeled color fields matching the other settings inputs, and About uses a **Release & license details** group heading with a subtle expanded-row background.
- Release notes and license notices on the About page now render as formatted headings, grouped sections, tables, and bullet lists with inline emphasis instead of raw Markdown source.
- **Clean cache…** in an app's details pane now opens a confirmation dialog and runs the standard quarantine-backed cleanup (or an explicit permanent deletion) instead of stopping at a read-only preview. Cache and log folders are cleaned by default, configuration folders only when configuration reset is enabled, and suspected user data or saves stay protected; runs are recorded in History and backup runs offer **View backups**.
- Selected leftover rows now share the accent-tinted background used by selected broken-reference rows, and unselected rows in both Cleanup lists show a hover fill.
- The leftover review header shows **No items selected** instead of **0 selected, about 0 B** when nothing is checked, such as after a review-only PC scan.

### Fixed

- Cleanup result lists now reserve space at the trailing edge for the overlay scrollbar, so row checkboxes, select-all controls, and cleanup actions no longer sit underneath the scrollbar and can no longer be clicked accidentally.
- Cleanup now skips selected leftovers that are in use or whose occupancy cannot be verified and continues cleaning the rest, instead of failing the whole batch. The outcome reports cleaned and skipped counts, the retained review marks each skipped item with its occupying process or uncertainty reason, and when every selected item is blocked nothing is changed and the selection stays available for adjustment.
- Dragging a scrollbar in Settings or a long cleanup result list now follows the pointer immediately instead of starting a glide animation that fought the drag, so scrolling long lists no longer stutters.
- Broken-reference checks unwrap `cmd /c` and `start` commands and expand environment variables before testing the target executable, so valid wrapper-based context-menu and URL-handler entries are not reported as broken.
- Shared-runtime entries with no static reference use a neutral advisory pill, and skipped broken references show an information icon instead of a disabled checkbox. **Scan this PC** is the single primary action while exact-name scanning is secondary, **Rescan this PC** appears only while a PC-wide result is open, shared-runtime **Show in list** is a clear secondary action, and icon-only broken-reference actions have accessible names.
- The Delete shortcut now applies only to installed-app lists, so it no longer opens an uninstall dialog from Settings, History, or Cleanup. Ctrl+F focuses the visible search field of the active page (the app search, the Settings filter, or the Cleanup exact-name field), closing a dialog or a focused field returns focus to that search field or the page root instead of the hidden app search, Ctrl+F is ignored while a dialog is open, and a completed broken-reference cleanup hands focus to its outcome bar.
- The History page shows its own name in the status bar instead of an installed-app count.

## [0.2.0] - 2026-12-29

### Added

- Native Windows desktop host: release builds open the interface without a console flash, carry the unis icon and version metadata, ship a synchronous `unis.com` CLI shim, enforce a single window instance, remember window placement and maximized state, and handle per-user RedirectionGuard cleanly.
- Redesigned **Settings** with a searchable category rail, clear category/section/row hierarchy, and About, Appearance, Safety, and Diagnostics groups with shorter names; application updates moved under **About**, release notes and license notices became full-width expandable rows, and portable-app folders can be registered from **Safety**.
- Appearance controls for theme, base tone with **Solid** and **Gradient** fills, accent swatches and custom colors, window materials including **Acrylic**, **Mica**, and **Mica Alt**, motion levels, and clearer Segoe UI typography. Theme, base-tone, material, and motion previews apply immediately.
- Right-click context menus, quick filter chips, CSV/JSON inventory export, customizable columns, Registry Editor jump, keyboard shortcut reference, optional Explorer context-menu integration, and dedicated **Manage in Settings** plus opt-in **Remove package…** actions for Store apps.
- Mouse **Back** and **Forward** buttons now navigate the window's history across top-level pages, Settings categories, and Cleanup tools; Back also closes an open dialog, and navigation events no longer leak to the page underneath.
- Motion polish: details pane show/hide animates its width and fade, Settings sub-pages fade and slide in the rail direction, About disclosures fade and rise, and all transitions follow the reduced-motion setting.
- Uninstall depth: tiered high-risk opt-in with guided force removal, opt-in verified in-app Store/MSIX removal, process termination and delete-on-reboot for locked files, sequential batch uninstall queue, installer-engine fingerprinting with opt-in silent-switch hints, semantic leftover badges, zero-daemon re-appearance alerts, Authenticode status, real disk footprint breakdown, install-cohort bundle hints, ecosystem discovery for Scoop / WinGet portable / Steam / Epic, user exclusions with editable rule overrides, and permission-denied recovery.
- Verified updater: signed-manifest update checks with Minisign Ed25519 verification, trusted-comment anti-downgrade binding, signed release-notes digest, optional ML-DSA hook, atomic replacement with launch-check rollback, CLI `unis update`, and in-app **Check now**. GitHub download acceleration and the network proxy are independent settings that can be combined; `HTTP_PROXY` / `HTTPS_PROXY` are used only as a fallback, and update failures report the actual HTTP status.
- Diagnostics and resilience: bounded redacted local logs, panic and SEH crash capture, `.pdb` symbols in releases, the in-app **Report a problem** composer, WARP software-rendering fallback, startup self-healing, an isolated icon worker, and versioned settings/history/backup schema migrations.
- Distribution: x64 and ARM64 portable executables and installers, combined checksum manifest, GitHub build provenance, SignPath Foundation signing hook, VirusTotal workflow, WinGet and Scoop manifests, localized installer, and Traditional Chinese (`zh-TW`) interface alongside English and Simplified Chinese.
- Cleanup intelligence: broken-reference sweep and confirmed cleanup for user PATH entries, context-menu commands, URL handlers, and optional firewall rules with quarantine backup by default, explicit permanent deletion, and one-time elevation for machine-scope entries; in-place cache slimming and config reset; user-registered portable-app folders with container-root protection; and a static shared-runtime advisor for VC++, .NET, and Java that never auto-selects runtimes.
- Cleanup workspace: a fixed left tool rail (**Scan leftovers**, **Broken references**, **Shared runtimes**) beside one right-hand workspace whose active result list is bounded, virtualized, and independently scrollable; **Scan this PC** is primary with exact-name scanning secondary, and broken-reference cleanup supports per-item and batch actions.
- Cleaner cleanup scans: **Scan this PC** also searches names from up to 16 recently successful uninstalls (review-only, never auto-selected), leftover discovery handles two-level vendor/product folders and version/architecture suffix normalization with bounded walks, broken-reference checks ignore unresolved `%NAME%` variables and quoted PATH entries, and shared-runtime analysis descends into app subfolders and recognizes common runtime display names.
- Interactive target locator with a screen window/popup picker, drag-and-drop inspection for `.lnk`, `.exe`, and folders, Explorer location reveal, and deeper association scans; CLI additions include `info`, `ecosystems`, `exclusions`, `force-plan`, `sweep`, `slim`, `portable`, `runtimes`, `scan --path`, and the opt-in read-only stdio `unis mcp` server.

### Changed

- Backups restore and deletion now run as non-blocking TaskBoard tasks with outcomes, and the Backups page shows quarantine age and size retention notices.
- Settings scrolls as a full-height page with its scrollbar at the far right edge while the settings column stays centered; cleanup uses the new left-rail workspace with compact flat rows and consistent bounded result containers.
- Details, Settings, Cleanup results, and dialog bodies share the same critically damped smooth wheel scrolling with nested containers consuming wheel input only while they can still move.
- Interface copy across the main window, cleanup tools, dialogs, and Settings now uses formal written wording, with aligned Simplified Chinese, Traditional Chinese, and English labels; search fields share the cleaner input style, the shortcut reference uses a two-column grouped card, and **Scan leftovers** uses a scan icon.
- Store apps hide the MSI and EXE installer-source filters that cannot match AppX/MSIX packages, and the category layout keeps MSI/EXE filters only where registry-backed entries can appear.
- The GitHub download-acceleration route and the network proxy are presented separately so they are no longer mistaken for competing options; older proxy values stored in the route field migrate automatically.

### Fixed

- The app details pane and Settings now smooth-scroll, and the Settings scrollbar no longer shrinks or detaches from the right edge while scrolling.
- Opening a registry key in Registry Editor now shows the standard Windows elevation prompt instead of failing with `process could not be started` (Windows error 740).
- Update checks no longer surface a generic IPC error; non-200 responses report their HTTP status, and a missing signed stable manifest reports an accurate error instead of offering an unusable update.
- Broken-reference cleanup deletes only targets captured in the published quarantine manifest, rechecks candidates immediately before changing anything, skips entries that became valid again or still contain unresolved environment variables, and requests elevation only for machine-scope targets.
- Failed, cancelled, timed-out, or receipt-less uninstall attempts no longer feed names into global leftover scans, and recent uninstall hints are deduplicated case-insensitively and capped at 16.
- Shared-runtime scanning no longer wanders through reparse points, is bounded to three folder levels and 96 files per app, and no longer misclassifies Java development kits or .NET Framework entries.
- Permanently removing leftover registry keys no longer fails with an access-denied error, and registry restores and backups correctly detect keys that already exist or are still present.

### Performance

- A freshly completed leftover scan now opens cleanup confirmation directly without a redundant full rescan, while cached or stale reviews verify only the selected targets first.
- Leftover, broken-reference, and shared-runtime results render only visible rows inside bounded virtual lists, so large reviews, long scans, and reopen-from-cache stay responsive.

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
