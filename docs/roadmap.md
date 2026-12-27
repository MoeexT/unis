# Roadmap

Only work with an agreed direction is listed. Rejected requests are in [wont-do.md](wont-do.md); current scope is in [scope.md](scope.md).

## M0 Process and scaffolding

- [x] Scope, non-goals, architecture, safety boundaries, development and release rules
- [x] Issue forms, PR template, `changes/` conventions
- [x] Cargo workspace (core / platform / app / ui / cli / unis) and a minimal GPUI window
- [x] CI skeleton
- [x] Build and run the minimal window on Windows
- [x] Release workflow skeleton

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

## M5 Trustworthy uninstall experience

- [x] Evidence-based cleanup decisions: group candidates by inferred app, explain the ownership evidence and possible impact, and lead with recommended, needs-decision, and untouched groups instead of raw rule categories
- [x] Guided complete uninstall: start from one action, show what the vendor uninstaller and unis will each do, continue from a successful uninstall to a confirmed cleanup preview, and keep the app identity without asking for its name again
- [x] Uninstall receipt: verify the app's registration and installation state after the vendor uninstaller exits and report confirmed removal, reboot pending, still present or unknown, what unis quarantined, and which changes unis cannot undo
- [x] Operation history and recovery: keep a local timeline of uninstall, cleanup, and restore outcomes, recheck reboot-pending operations on the next launch, and restore a cleanup or selected items from it
- [x] Ownership lookup: accept a file, folder, or selected window, show the likely installed app and its evidence, and open that app's uninstall flow or review it as an orphan candidate

## M6 Modern app coverage

- [x] AppX/MSIX inventory: list current-user packages alongside desktop apps, filter system and framework packages, and open Windows Settings for management
- [x] AppX/MSIX removal design: verify package identity, supported removal behavior, and the boundary between in-app removal and the Windows Settings handoff before committing to in-app uninstall

## M7 Desktop host, identity, settings hierarchy, and daily usability

Bridge the gap between a working early prototype and a native Windows desktop application that feels complete on first launch.

- [x] Native Windows executable polish: build GUI releases with `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` so double-clicking `unis.exe` never flashes a console window; ship a lightweight sibling `unis.com` console shim (with `AttachConsole` fallback for standalone portable `unis.exe`) so terminal calls stay synchronous, redirectable, and exit-code accurate; embed a custom brand icon (`.ico`/`.svg`), PE `VERSIONINFO`, and Windows application manifest (`PerMonitorV2`, `LongPathAware`, OS compatibility)
- [x] Single-instance coordination and window memory: enforce a single GUI instance (`CreateMutex` + activate existing window on relaunch), persist window placement, monitor, maximized state, and details-pane width across DPI changes, and handle Inno Setup `RedirectionGuard` cleanly when launched from a per-user installer
- [x] Settings information architecture and visual hierarchy redesign: replace the current flat single-column scroll (where group headers and inner item titles share similar weight) with a left category rail (**General**, **Appearance & motion**, **Uninstall & cleanup**, **Safety & advanced**, **Updates & diagnostics**, **About**) plus optional settings search and clear L1 category / L2 group / L3 setting-row typographic and surface separation; house practical user options cleanly in Settings (language, startup tab, column visibility & widths, window placement memory, Delete confirmation toggle, default uninstaller timeout, auto-scan leftovers after uninstall toggle, quarantine backup defaults/retention, leftover exclusion list & rule paths, high-risk opt-in switches, PATH & Explorer context-menu integration, update channel/route, diagnostics)
- [x] Daily-use desktop interactions: add right-click context menus across installed apps, leftover items, history entries, and backups (uninstall, scan leftovers, open install folder, open in Registry Editor, copy fields, exclude); support customizable visible columns, resizable/collapsible details pane, quick filter chips (large, recent, broken, MSI/EXE, current-user/all-users), a keyboard shortcut reference, exporting the app list (CSV/JSON), and optional Windows Explorer context-menu integration (opt-in in Settings, backed up, and cleanly removed on toggle-off or self-uninstall)
- [x] About, transparency, and GUI self-uninstall: add an About category showing version, commit, build channel, architecture, embedded `LICENSE` and `THIRD_PARTY_LICENSES.md` (`cargo-about`), in-app release notes / What's New, official download verification info, and a guided **Remove unis from this PC** UI flow
- [x] Complete TaskBoard migration for backups: move restore and backup deletion off the legacy blocking busy modal onto `TaskBoard`, add per-item inspection and selective restore inside Backups (matching History), and surface quarantine disk usage and old-backup cleanup controls

## M8 Uninstall depth, high-risk opt-in, and cleanup reliability

Close the everyday functional gaps needed to replace mature uninstall utilities with a clear tiered safety model: safe defaults and unbreakable structural root protection, while letting informed users unlock high-risk removals with prominent warnings and explicit confirmation.

- [x] Tiered high-risk removal and guided force removal: detect broken entries (missing uninstaller or vanished install location) and provide a guarded force-removal workflow; keep standard allow-listed paths in the default flow while allowing users to explicitly unlock and confirm **non-allow-listed custom paths** and **system components** behind prominent danger warnings (never pre-selected; quarantine backup stays on by default; structural OS roots such as drive roots, `%SystemRoot%`, `System32`/`SysWOW64`, `Program Files` root, user profile roots, and junction/symlink traversal remain unconditionally forbidden)
- [x] In-app AppX/MSIX removal: implement exact package full-name verification, clear per-user vs all-users, dependency, and app-data impact warnings, non-cancellable deployment progress on `TaskBoard`, post-removal re-enumeration verification, and high-risk danger confirmation for system/provisioned packages when unlocked (following the boundary checklist in [design.md](design.md#appxmsix-removal-boundary))
- [x] Actionable locked-file resolution: extend Restart Manager occupancy results with user-confirmed recovery paths — guided termination of locking processes (showing PID, executable path, privilege level, and prominent danger warnings for elevated or system-adjacent processes; never auto-killing and never bypassing Windows kernel/PPL protections) or opt-in delete-on-reboot (`MoveFileExW` with `MOVEFILE_DELAY_UNTIL_REBOOT`), recorded clearly in uninstall receipts and operation history
- [x] Queued batch uninstall: allow multi-selecting apps to run sequential uninstalls in `TaskBoard`, preserving per-app receipts and offering consolidated leftover review without auto-cleaning
- [x] Installer engine fingerprinting and opt-in silent hints: inspect EXE uninstallers read-only to recognize common installer frameworks (such as NSIS, Inno Setup, WiX Burn, InstallShield, and Squirrel) and surface inferred silent switches as a clearly labeled opt-in suggestion when `QuietUninstallString` is absent — never guessing implicitly or accepting arbitrary caller arguments in the elevated helper (which must independently verify the fingerprint and allow-listed switch), and keeping interactive fallback available (see [safety.md](safety.md))
- [x] Semantic leftover hints: classify leftover candidates using path and filename heuristics (without reading file contents) so previews distinguish likely user data or saves from disposable caches, logs, and crash dumps without auto-selecting ambiguous data
- [x] Zero-daemon re-appearance detection: compare the current installed inventory in memory against local `History` entries for confirmed uninstalls on launch, highlighting programs that returned with their prior uninstall date and current install clues and allowing per-entry dismissal
- [x] Richer inventory metadata and real disk sizing: add bounded, cancellable background install-folder size calculation (cached) when `EstimatedSize` is missing or stale, read `ModifyPath` / `URLInfoAbout` / `HelpLink` to support Modify/Repair actions, surface executable Authenticode signature status, and evaluate bounded discovery of common user ecosystems (such as Scoop / WinGet portable installs and major game libraries)
- [x] True disk footprint breakdown (read-only): combine background disk sizing with existing app-to-data path associations to show per-app storage split across program files, associated user data, and caches/logs without blocking startup or modifying files
- [x] Install-cohort bundle hints: group apps installed within a tight time window that share a code-signing publisher or parent directory, surfacing read-only related-app hints in details and uninstall confirmation so bundled companions can be reviewed or added to the batch queue without auto-selection
- [x] User exclusions and editable rules: persist a user-managed ignore list for leftover paths, registry keys, and apps (manageable from context menus and Settings) so recurring false positives stay suppressed across scans, and support documented user-editable rule overrides (as noted in [wont-do.md](wont-do.md))
- [x] Structured permission-denied recovery: wire structured access-denied evidence from platform operations into the shared `permission-denied` state view with explicit elevation-retry or Windows Settings handoff actions

## M9 Observability, crash resilience, and runtime hardening

Make real-world failures diagnosable without telemetry and protect the main process from hostile drivers, broken shell extensions, and interrupted operations.

- [x] Bounded, redacted diagnostic logging: implement the `%LOCALAPPDATA%\unis\logs\` file logger specified in [safety.md](safety.md) with buffered/background writes, size-based rotation, automatic scrubbing of usernames, machine names, and user profile paths, and clean handle closure before self-uninstall
- [x] Crash capture and release symbols: install a panic hook and Windows SEH exception recorder that flush queued diagnostic logs before exit, and ship `.pdb` symbol archives alongside releases for post-mortem triage
- [x] In-app "Report a problem" diagnostics composer: assemble a locally scrubbed report (unis version, Windows build, install mode, settings summary, memory/window facts, recent rotated logs) that users can inspect in full before copying, saving, or opening a prefilled GitHub Issue
- [x] Graphics and host resilience: add a one-shot graphics-startup crash marker that automatically falls back to software rendering (WARP) after a DirectX startup abort, verify DWM/compositor-loss recovery, isolate third-party Shell icon extraction from crashing the main UI process, and detect/recover stale `.staging-*` quarantine directories or leftover IPC files on startup
- [x] Explicit data schema migrations: introduce versioned migration steps for `settings.json`, `history.json`, and backup manifests so upgrades preserve user data cleanly across releases

## M10 Distribution, trusted updates, and multi-arch delivery

Bring delivery, update security, and trust signals up to the bar expected of a mature open-source Windows utility, extending the existing tag-triggered GitHub Actions release pipeline (`.github/workflows/release.yml`, which already builds and uploads x64 portable/installer/`LICENSE`/`SHA256SUMS.txt` assets on `v*` tags).

- [ ] In-app updates with cryptographic verification: add opt-out/configurable update checks (stable, rc, and nightly channels) reading signed channel manifests (`latest.json` / `rc.json` / `nightly.json`) from GitHub Releases; verify **Minisign** signatures with version binding (anti-downgrade) and add optional **ML-DSA** post-quantum dual-signature hardening; verify signed release notes; perform atomic replacement with automatic rollback when the new build fails to launch; support optional user-configured mirror or HTTP proxy routing
- [ ] ARM64 Windows builds: cross-compile, package, verify, and publish `aarch64-pc-windows-msvc` portable executables and installers alongside x64 in `.github/workflows/release.yml`
- [ ] Free open-source code signing and supply-chain provenance: onboard **SignPath Foundation (`SignPath.io`)** Authenticode signing for tagged release builds with automated signature verification in CI; publish `.pdb` symbol archives, automated VirusTotal scan results, and GitHub Artifact Attestations (`gh attestation verify`); add root `SECURITY.md`, `PRIVACY.md`, public code-signing policy, and official-download anti-impersonation guidance
- [ ] Package managers and installer polish: automate **WinGet** (`microsoft/winget-pkgs`) manifest generation/validation and provide a **Scoop** manifest; publish versionless `latest` asset aliases; upgrade `installer/unis.iss` with localized languages (starting with `zh-CN` and `en`), high-DPI light/dark wizard artwork, `SetupLogging=yes`, atomic exe swap/rollback in Pascal `[Code]`, sibling `unis.com` installation, and an optional "Add `unis` CLI to user PATH" task
- [ ] Internationalization foundation: add proper pluralization support (replacing `item(s)` / `backup(s)`), automated locale key/placeholder parity checks, and readiness for additional community languages (`zh-TW`, `ja`, `de`, etc.)

## M11 Engineering maturity, quality automation, and 1.0 readiness

Keep the codebase maintainable as features grow and close the gap between documented quality rules and automated CI enforcement.

- [ ] Codebase modularization: split `crates/ui/src/inventory.rs` (22k+ lines) into focused page, dialog, table, details, settings, history, and test modules; decompose other large files (`leftover.rs`, `cli/src/lib.rs`, `backup.rs`) and guard against module dependency cycles
- [ ] Unified `cargo xtask` and policy-as-tests: implement `cargo xtask check` / `verify` (file-scoped validation routing), `changes/` assembly into bilingual changelogs, and `cargo-about` notice generation; enforce theme tokens, zero hardcoded UI copy, locale completeness, and crate layer boundaries via automated source checks
- [ ] Executable `unis-probe` and real Windows UIA accessibility CI: implement the `unis-probe` runner to execute `tools/unis-probe/steps/*.json` without stealing foreground focus, add layout/text-truncation audits, and run automated Windows UI Automation (`uia-scan`) checks alongside manual NVDA verification
- [ ] Expanded performance, binary-size, and nightly regression gates: enforce `.exe` and installer size budgets plus GUI cold-start, idle memory, scroll frame-time, and handle-leak checks; run registered `#[ignore]` machine tests and real previous-release-to-HEAD upgrade smoke in nightly CI; add `cargo-shear` and docs-only path filtering to `ci.yml`
- [ ] Opt-in read-only local MCP interface: provide an on-demand stdio command (`unis mcp`, off by default, never a resident HTTP/RPC listener) letting local AI clients query installed apps, history, uninstall receipts, and read-only ownership lookup
- [ ] Product presentation and user documentation: upgrade `README.md` and add `README.zh-CN.md` with brand logo, light/dark screenshots, interaction demos, direct download table, and verified comparison against Windows Settings; publish user-facing Quick Start, FAQ (AGPL, SmartScreen, backups, known limits), and keyboard shortcut docs; finalize the 1.0 contribution policy

## M12 Post-1.0 cleanup intelligence and optimizations

Follow-up optimization features planned after 1.0 that build on M8's sizing, occupancy, semantic-hint, and ecosystem foundations while preserving strict read-only verification and backup-first boundaries.

- [ ] Broken-reference cleanup (404 sweeper): detect and back up dead environment and registration references whose target path or executable no longer exists — starting with `PATH` entries, Shell context-menu verbs, and custom URL protocol handlers, then Windows Firewall rules once manifest backup/restore covers firewall definitions; restrict reporting to fixed local volumes (or explicitly flag offline removable/network drives) to prevent false positives
- [ ] In-place cache slimming and app reset: let users clear verified caches or reset broken configuration for an installed app without uninstalling it, gated on M8 occupancy handling and semantic hints, keeping quarantine backup enabled by default and never pre-selecting suspected user data or saves
- [ ] User-registered portable app directories: extend M8's non-registry discovery model so users can register custom portable-tool folders as a distinct source with association scanning, quarantine backup, and guided removal, while strictly protecting shared container roots so a parent tools directory can never be targeted as a single app
- [ ] Orphaned shared runtime advisor: run an on-demand `TaskBoard` static analysis of PE import tables, `.runtimeconfig.json`, and MSI `SharedDLLs` reference counts across discovered apps to show which programs reference each VC++ / .NET / shared runtime; clearly label unreferenced runtimes as "no static reference found among scanned apps" (acknowledging dynamic-load and untracked-tool blind spots) and never auto-select them for removal

## Cross-cutting quality gates

These apply to every feature above and are part of its definition of done:

- **Do not trap the user in progress**: scans, backups, waits, cleanup, and restores keep the main window usable where Windows and vendor uninstallers allow it. Progress remains available without requiring one modal dialog to stay open, dismissing it never silently cancels or hides unfinished work, and cancellation copy states what has already happened and what can still change.
- **Progressive disclosure with clear hierarchy**: the default view explains the decision and outcome, while Settings organizes configurable options under clear L1/L2/L3 categories instead of scattering ad-hoc toggles or hiding useful defaults. Commands, rules, paths, and raw errors remain available under optional details.
- **Accessibility and interaction quality**: a feature is complete only with keyboard and screen-reader (UIA/NVDA) paths, 100–200% scaling, reduced motion, focus restoration, stable selection and scroll position during updates, and Chinese/English copy.
- **No silent regressions**: new UI surfaces obey semantic theme tokens, source policy checks, binary-size and frame-time budgets, and never write unredacted user data to logs or diagnostics.

## Evaluate later (post-1.0)

- Install Tracker (USN Journal / ETW installation monitoring)
- App freeze / cold-storage vault (compress and archive infrequently used apps with `zstd` while detaching registrations, with one-click thaw back to the original state)
- Installed-app snapshot diff and migration export (`unis snapshot` / `unis diff` to track additions and version changes against a baseline, batch-remove trial apps, or export a clean machine setup list)
- Signed, zero-code declarative community rule packs (auditable data-only path and registry patterns extending M8's user-editable rules without running third-party code)
