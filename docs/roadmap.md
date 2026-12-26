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
- [x] Global leftover discovery: find likely leftovers in common install and app-data locations when the app is no longer known by name, show the evidence, and keep name-only matches in "needs review"
- [x] Global scan progress and cancellation: show the current phase and checked locations or discovered candidates, use a determinate bar only where a total is known, keep the main window usable, and cancel read-only work without replacing previous results or enabling cleanup from a partial scan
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

## M4 unis interaction foundation

- [x] Define the unis interaction model: a persistent main workspace for browsing and running tasks, dialogs only for decisions that need immediate attention, one primary action per context, progressive disclosure, stable focus and selection, and a visible way back to unfinished work
- [x] Build the reusable set of controls and states for buttons, inputs, selections, notices, progress, confirmations, disclosure, and empty, loading, error, and permission-denied views; their keyboard, focus, destructive, disabled, and recovery behavior must be consistent
- [x] Make the theme part of the interaction model: use semantic tokens for every surface and control state across light, dark, and follow-system modes, verify contrast and Windows 10/11 fallbacks, and distinguish selection, focus, warning, and destructive actions without relying on color alone
- [x] Define unis's motion language: use short, interruptible transitions to explain navigation, task state, dialog entry and exit, disclosure, and list updates; preserve focus, selection, and scroll position while content changes, and provide immediate equivalents under Windows "reduce motion"
- [x] Expose appearance and motion as user settings: theme mode, base palette, accent color, window material, and motion level, follow-system choices, per-section reset, persistence, contrast enforcement, and explicit unavailable states for materials the current Windows version cannot render
- [x] Prove the model on the existing find app -> uninstall -> progress/result -> leftover preview -> backup/restore flow, removing redundant modal steps without weakening confirmation or safety, and use it as the pattern for later work
- [x] Establish fictional-data visual baselines for light and dark themes, Chinese and English, 100–200% scale, and every key state; use them to review hierarchy, spacing, copy, focus, motion, and state transitions rather than relying only on functional tests

## M5 Trustworthy uninstall experience (planned)

- [x] Evidence-based cleanup decisions: group candidates by inferred app, explain the ownership evidence and possible impact, and lead with recommended, needs-decision, and untouched groups instead of raw rule categories
- [x] Guided complete uninstall: start from one action, show what the vendor uninstaller and unis will each do, continue from a successful uninstall to a confirmed cleanup preview, and keep the app identity without asking for its name again
- [x] Uninstall receipt: verify the app's registration and installation state after the vendor uninstaller exits and report confirmed removal, reboot pending, still present or unknown, what unis quarantined, and which changes unis cannot undo
- [x] Operation history and recovery: keep a local timeline of uninstall, cleanup, and restore outcomes, recheck reboot-pending operations on the next launch, and restore a cleanup or selected items from it
- [x] Ownership lookup: accept a file, folder, or selected window, show the likely installed app and its evidence, and open that app's uninstall flow or review it as an orphan candidate

## M6 Modern app coverage (planned)

- [ ] AppX/MSIX inventory: list current-user packages alongside desktop apps, filter system and framework packages, and open Windows Settings for management
- [ ] AppX/MSIX removal design: verify package identity, supported removal behavior, and the boundary between in-app removal and the Windows Settings handoff before committing to in-app uninstall

## Cross-cutting quality gates

These apply to every feature above and are part of its definition of done:

- **Do not trap the user in progress**: scans, backups, waits, and cleanup keep the main window usable where Windows and vendor uninstallers allow it. Progress remains available without requiring one modal dialog to stay open, dismissing it never silently cancels or hides unfinished work, and cancellation copy states what has already happened and what can still change.
- **Progressive disclosure**: the default view explains the decision and outcome. Commands, rules, paths, and raw errors stay available under optional details instead of creating separate basic and advanced modes or adding a setting for every preference.
- **Accessibility and interaction quality**: a feature is complete only with keyboard and screen-reader paths, 100–200% scaling, reduced motion, focus restoration, stable selection and scroll position during updates, and Chinese/English copy.

## Evaluate later

- ARM64 build and tests
- In-app updates and signing
- Install Tracker
- More interface languages
