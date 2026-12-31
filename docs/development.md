# Development guide

## Requirements

- Build and run: Windows 10 1809+ or Windows 11 (x64)
- Rust stable, MSVC toolchain (`stable-x86_64-pc-windows-msvc`)
- Visual Studio Build Tools 2022 (C++ build tools and Windows SDK)
- Optional tools: Inno Setup 6.7.4+ (installer packaging), `cargo-nextest`, `cargo-shear`, `cargo-deny`, `typos-cli`
- WSL2 is only for editing, scripts, and docs; build, test, and run the GUI on Windows
- `rust-toolchain.toml` pins the stable channel with `rustfmt` and `clippy` components

## Windows toolchain (install as needed)

Open PowerShell as administrator and run as needed:

```powershell
winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
winget install --id Rustlang.Rustup -e
winget install --id JRSoftware.InnoSetup -e
rustup default stable-x86_64-pc-windows-msvc
```

- Installing Build Tools needs administrator rights and UAC confirmation.
- Keep the repository on a Windows filesystem (for example `C:\Users\<name>\projects\unis`), not on a `\\wsl.localhost\...` path, to avoid slow cross-filesystem I/O.
- Pure-logic crates may be iterated quickly in WSL with `cargo test -p unis-core`; anything involving `windows`, GPUI, or the GUI builds and runs on Windows.

## Common commands

```bash
cargo run -p unis                  # start the GUI
cargo run -p unis -- list --json   # CLI
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1  # portable + installer
$env:UNIS_DISPOSABLE_MACHINE = '1'; powershell -ExecutionPolicy Bypass -File scripts\smoke-install.ps1 -SetupPath dist\old\unis-0.1.0-x64-setup.exe -UpgradeSetupPath dist\new\unis-0.2.0-x64-setup.exe -PortablePath dist\new\unis-0.2.0-x64.exe
cargo build --release --locked -p unis --bin unis
cargo run --release --locked -p unis-app --example perf -- --unis-exe target\release\unis.exe --output target\perf-report.json
powershell -ExecutionPolicy Bypass -File scripts\check-perf.ps1  # compare with .github\perf\budgets.json
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo audit
cargo deny check
cargo shear
typos
```

The full check entry point will later be unified under `cargo xtask check` (fmt, clippy, tests, audit, unused dependencies, spelling, copy, and docs checks). Until then run the items above from the table. `scripts\smoke-install.ps1 -ValidateOnly` validates scripts and input paths without modifying the system; real install smoke runs only on disposable machines or CI.

In WSL you can run `cargo test -p unis-core`, `cargo clippy -p unis-core -p unis-platform -p unis-app -p unis-cli --all-targets -- -D warnings`, and `cargo test -p unis-cli`; `unis-ui` and the `unis` executable depend on GPUI and must be built and run on Windows.

## Validation levels

Full rules are in [AGENTS.md](../AGENTS.md#validation-scope-and-frequency). Core principles:

- Run only the minimal sufficient checks for the change, batched once the batch converges.
- Documentation changes need only fact and link checks, no build.
- Changes to public interfaces, data formats, dependencies, or build chains, and pre-release, run the full check.
- In the final reply, state what ran, what did not, and why.

## Test strategy

- Cleanup scan progress and cancellation: platform observers (`BrokenRefScanObserver`, `RuntimeAnalysisObserver`) are tested for ordered phase or app progress, throttled counts, and cancellation before the next reference, directory, or app; `unis-ui` headless tests cover the broken-reference and shared-runtime task dock (indeterminate and determinate bars, checked/found counts, files scanned, current app in details, cancel and retry keeping previous results), the cleanup task dock at 100/125/150/200% scale, the broken-reference confirmation dialog at the same scales, and its padded target and backup layout.

### Unit tests (`unis-core`)

- Cover `UninstallString` / `QuietUninstallString` parsing, MSI ProductCode extraction, registry paths and 64/32 view rules; Windows path normalization and rejection boundaries; leftover classification for protected paths, reparse points, allow-listed sources, and ownership evidence; snapshot plans for file associations, COM registrations, services, Run/RunOnce values, scheduled task files, and discovered registry candidates; startup registry-value snapshot roots and snapshots; global scan name selection (case-insensitive deduplication, excluding names owned by installed apps and those matching system containers, hidden items, GUIDs, or SIDs) and the global scan roots and name-match plan; search-term generation (exact-name token expansion and planned paths; global full-name and compact terms without vendor tokens or planned paths) and mapping discovered registry keys/values to typed roots; snapshot plan deduplication, file/registry snapshot diffs; leftover preview grouping and deduplication, default selection (safe selected, review unselected, protected unselectable), selection summary and preservation of explicit choices and defaults across rescans, and nested path-space deduplication; occupancy model and decisions (process dedup/sort by PID and start time, unchecked/truncated/failed kept unknown, directory occupancy, duplicate observation merging, registry keys not applicable); backup manifest serialization, path and dedup validation, registry export text, and SHA-256.
- Appearance tests cover strict `#RRGGBB` parsing, every base-tone and accent preset in light and dark themes, minimum text/control/focus contrast, custom accent adjustment, status colors remaining independent of the accent, system theme/accent/animation resolution, real-material capability and fallback reasons, and high-contrast overriding custom colors and material. Motion tests verify full, reduced, and off transitions; following Windows with animations disabled resolves to off, while an explicit motion choice still overrides the system state.
- Fixtures live in `fixtures/` with fictional names (Contoso) and synthetic data, never real machine info.

### Platform tests (`unis-platform`)

- Use traits to inject in-memory registries, temp directories, and fake processes; unit tests never write the real registry or delete real files. Process wait loop tests verify the cancel signal stops waiting within the polling interval without terminating the target.
- File snapshots verify nested files, missing roots, entry/depth limits, and directory junctions not being followed in temp directories; real registry snapshot reads live only in the machine-test list below.
- Leftover location discovery verifies that only top-level child directories are listed, sorted case-insensitively, missing roots return no entries, and files are ignored in temp directories. Registry discovery normalizes search terms case-insensitively, treats slashes like backslashes, drops one-character terms, and matches key names and string values; candidate collection is read-only and bounded by fixed caps. Observed discovery and snapshot entry points report progress and return `ScanCancelled` when the observer asks to stop, including inside directory, registry key/value, and snapshot loops.
- Occupancy detection verifies nested file collection, reparse points not followed, entry/depth/time limits, directory handle probes, and Restart Manager failure bisection in temp directories; real Restart Manager queries live only in the machine-test list.
- Appearance conversion and capability tests verify Win32 color formats and the Windows 11 build, desktop-composition, and renderer requirements for Mica. Settings tests verify appearance round trips, old files remaining readable with stable defaults for missing fields, invalid appearance values falling back independently without losing valid preferences, corrupt/oversize fallback, and atomic replacement in temp directories.
- Backup and restore verify file/directory round trips (including empty dirs and read-only files), overwrite and conflicts, forced copy fallback, locked-source rollback, protected-path and junction rejection, tampered manifest/payload rejection, count limits, and skipping targets that disappeared before cleanup plus reporting nothing to clean without an empty backup when all are gone. Backup cancellation verifies rollback of completed targets and progress reporting in temp directories, no source moved when cancelled mid-target, and staging preserved on incomplete rollback; the app layer verifies observer stage/completion forwarding, skipped counts, nothing-to-do outcomes, no backup started when cancelled before/after occupancy checks, and occupancy-blocking/rollback-state propagation. Permanent deletion verifies target removal without creating a backup, read-only files, missing targets, recursive junction preflight, cancellation between targets with irreversible counts, and the app layer's occupancy blocking, progress forwarding, partial-failure reporting, and no-rollback cancellation semantics.
- Broken-reference cleanup tests verify quoted PATH entry trimming, unresolved environment placeholders being skipped, PATH normalization and selective removal, one backup target for multiple PATH entries, strict shell/URL/firewall target derivation, sandbox PATH read/write/removal and cleanup, the `HKCU\Environment\Path` backup allow-list, and that backed-up cleanup deletes only registry targets captured in the manifest; no test changes the real registry or user PATH.
- Shared-runtime advisor tests cover display-name classification, PE import parsing, `.runtimeconfig.json` analysis, bounded nested folder traversal, depth and file limits, and unreferenced-runtime disclaimers. Leftover scan tests cover uninstall-history name hints, including case-insensitive deduplication, the 16-entry cap, failure and cancellation filtering, installed-app exclusion, and review-only results.
- Interface settings: verify default paths (prefer `UNIS_SANDBOX_ROOT`, else `%APPDATA%\unis`), missing/corrupt/oversize fallbacks, per-field tolerance, column-width clamping, atomic save round trips, and idempotent reset in temp directories; never read or write real user settings.
- Self-uninstall: verify sandbox and per-user path resolution, invalid/relative base rejection, allow-list target validation, file-kind and root/child junction rejection without touching targets outside the link, preserving non-empty backup area and unrelated files, repeatable cleanup, and sibling regular `unins000.exe` detection in temp directories; launching the Inno uninstaller is covered by CLI fake backends, never by running the real uninstaller in tests.
- Leftover scan use cases verify installed-app snapshot plans, candidate scans for uninstalled apps by name or registry id (install folders, app data, shortcuts, app software/uninstall keys, file associations, COM registrations, services, startup values, and scheduled tasks; all name matches classified as needs review), registry discovery extending both manual and global plans (global discovery uses full orphan names rather than vendor tokens or every planned path; manual scans keep tokens and paths), invalid names not triggering snapshots, and preview default selection; post-uninstall scans reuse the same plan with a baseline and keep the snapshot diff, falling back to standalone scans when the baseline is missing or capture fails. Global scans verify orphan folder and uninstall-key names from the allow-listed sources become review-only name matches, discovered candidates cover services, startup entries, file associations, COM, scheduled tasks, and uninstall keys without selecting anything by default, installed apps and system containers are excluded, an empty plan skips snapshot capture, and discovery failures propagate. Observed scan variants verify ordered phase progress (discovery, registry matching, snapshot, evaluation), cancellation propagation from discovery and snapshot observers with the reached phase preserved, and that no preview session is produced after cancellation.
- Tests needing real system calls are marked `#[ignore]` and registered in the machine-test list below.
- Sandbox convention: tests redirect settings, logs, backups, and IPC to a temp directory via `UNIS_SANDBOX_ROOT`; `UNIS_DISPOSABLE_MACHINE=1` is the switch for real install/uninstall/deletion tests.

### Integration and machine test list

Run only on disposable machines or CI with `UNIS_DISPOSABLE_MACHINE=1` set:

- Real MSI silent uninstall and exit codes (including 3010/1603)
- Real MSI product read-only enumeration (`unis_platform::msi::system::tests::enumerates_real_msi_products`)
- Real AppX/MSIX package read-only enumeration (`unis_platform::appx::tests::enumerates_real_appx_packages`)
- Real EXE uninstaller interactive/silent paths and UAC cancellation
- Real registry 64/32 view enumeration and HKLM/HKCU uninstall entry reads
- Real registry read-only snapshot reads (`unis_platform::snapshot::tests::captures_real_registry_key`)
- Real registry backup and restore (`unis_platform::backup::tests::windows_tests::backs_up_and_restores_a_real_registry_key`)
- Real registry permanent deletion (`unis_platform::backup::tests::windows_tests::permanently_deletes_a_real_registry_key`)
- Real registry missing keys/values treated as nothing to clean (`unis_platform::backup::tests::windows_tests::treats_missing_registry_keys_and_values_as_nothing_to_do`)
- Real file deletion (long paths, read-only, junction/symlink rejection) and restore
- Restart Manager occupancy detection (`unis_platform::occupancy::system::tests::queries_real_restart_manager_for_idle_temp_file`)
- Real Windows theme, accent, transparency, animation, high-contrast, and material capability snapshot (`unis_platform::appearance::tests::reads_real_system_appearance`)
- Elevation helper allow-list and rejection paths

Register the full path of new machine tests in this section; non-`#[ignore]` subprocess helper tests need no registration.

### CLI contract tests (`unis-cli`)

- Cover argument parsing, human-readable output, `--json` schema, and exit codes (`0`, `1602`, `183`; uninstall also distinguishes `3010`/`1641`/`1603` and cancel-wait `1602`/`wait_cancelled`).
- Use fake backends to verify `scan` grouped previews, default selection, `--include-review`, `--no-backup`, `--dry-run`, `--yes`, no confirmation when nothing is selected, success with no empty backup when all targets disappeared before cleanup, deleted/skipped JSON fields without a manifest for permanent cleanup, skipped counts when partially missing, `--global` routing to the global scan with a review-only `global` preview that selects nothing without `--include-review`, the conflict between `--global` and a target, the missing-target error, and `restore` conflict exit codes, `--overwrite`, and `--dry-run`; `uninstall` verifies baseline capture precedes the uninstaller, leftover summary on success (including reboot required) with `--json` extension fields, baseline-missing fallback, no scan on failure, no scan on cancel-wait, and scan failure not changing the uninstall result; tests trigger no real cleanup or restore.
- `--uninstall` contracts cover argument conflicts and dependencies, installed build launching the sibling Inno uninstaller after confirmation, portable build cleaning owned data after confirmation, `--quiet` without prompts or launching the uninstaller, `--dry-run` changing nothing, `--json` schema and backup-preservation field, declining returning `1602`, non-interactive missing `--yes` erroring, and cleanup failure returning an error; tests use fake backends and never touch real user data.

### UI tests

- `unis-ui` `#[gpui_kit::test]` headless tests cover background loading, search and filter clearing, top navigation between Software, Store apps, System components, Updates & patches, History, Cleanup, and Settings (Store apps separated from desktop software), Ctrl+Tab/Ctrl+Shift+Tab and Ctrl+1–7 page shortcuts while search is focused, column-header clicks toggling descending/ascending without a third state while keeping the selected app, background icon loading and letter fallback, Chinese/English and theme switching, keyboard focus, error retry, empty states, and minimum 900×560 layouts at 100/125/150/200% scale with in-memory fakes. Leftover preview covers the three groups, default selection and checking, disabled protected items, clear and reset defaults, empty state, Chinese/English and dark theme, snapshot comparison summary, long-result scrolling, and scaled layout. The **Scan leftovers** card on the Cleanup page covers empty-input validation, Enter submission, background scan results, failure outcomes with retry, case-insensitive target cache reuse after trimming, preserved selection and scroll position when the same review resumes, explicit **Rescan** that preserves both selected and cleared choices for survivors, and independent targets. **Scan this PC** is the primary action above the exact-name section, and reads **Rescan this PC** only while a PC-wide review is inline. Global scanning covers the review-only preview with nothing selected, localized scope, cancellation phase and retry without caching, failure, cached **View last results**, explicit rescan, failure preserving previous results, cleanup refresh that drops vanished items and preserves surviving choices, long-result scrolling, and the cleanup scan card at all supported scales. Large global reviews virtualize their rows: only a bounded window of rows is built for thousands of entries, scrolling reaches the last row, selection works on scrolled rows, and reopening cached results through **View last results** reuses the same review without scanning again and keeps its scroll position and choices. Task workspace tests cover the dock, collapsed strip, outcome, and review strip; phase/count/PID updates; detail disclosure retained across hide and return; focus moving to tasks, modal traps, search on hide/dismiss, and the task surface on return; Esc hiding rather than cancelling; a chained post-uninstall scan preserving a hidden view; cancel queuing into a disabled **Cancelling…** state and ignoring later progress; uninstall cancel-wait leaving the uninstaller running and starting no scan; read-only scan cancellation discarding partial data while keeping previous results; cleanup cancellation preserving review state and accurate rollback/publication copy; retry, review, continue-cleanup, and view-backups outcome actions; cleanup success invalidating cached scans and stale parked reviews; failed cleanup restoring the review with its error and selection; nothing-to-clean, partial-skip, permanent deletion, protected-only, and refresh-failure outcomes; mode/command confirmation, baseline-before-uninstall ordering, and no cleanup invocation before explicit confirmation. Layout tests cover long task outcomes and review-strip names in light/dark themes and Chinese/English at 100%, 125%, 150%, and 200% scale, including scrolling an outcome until its primary action is visible. Backup tests cover list/empty/error retry, restore conflict confirmation, explicit overwrite, delete confirmation/failure, TaskBoard restore/delete outcomes, and dialog scale. Keyboard Delete/Esc and dialog overlays leaving the title bar uncovered for dragging are also covered. Run: `cargo test -p unis-ui --locked`.
- Settings and top-navigation tests cover startup load and application of language, appearance, motion, legacy system-item visibility, and column widths; switching between Software, Store apps, System components, Updates & patches, Cleanup, and Settings without a settings dialog; changes and both appearance-only and full reset on the settings page; title-bar toggles saving; column-width clamping and reset; read/write error fallback; Ctrl+Tab/Ctrl+Shift+Tab and Ctrl+1–7 page shortcuts (including while search is focused); the Cleanup page's Scan leftovers workspace, broken-reference and shared-runtime workspaces, detail actions, option changes retaining the previous report with a stale notice, and app-list jump; and the settings page fitting 900×560 at 100/125/150/200% scale via an in-memory fake settings backend. Scrolling the page body reaches column reset and applies it when the window is short.
- Cleanup workspace and navigation tests cover the left tool rail and single right-hand workspace, independent bounded-height virtualized result lists, smooth scrolling inside each active list, single-item and batch broken-reference cleanup with backup choice, stale notices, and mouse back/forward navigation across pages, Settings categories, Cleanup tools, and dialogs. Page-scoped shortcut tests verify that Delete only acts on installed-app lists, Ctrl+F focuses the visible search field of the active page, dialog cancellation returns focus to the page root instead of the hidden app search, and the History page shows its own status-bar label.
- Appearance UI tests cover theme, base palette with miniature surface previews, system/preset/custom accent, solid/Mica material, and system/full/reduced/off motion choices; background system-theme/accent/transparency/animation/high-contrast changes; saved explicit choices surviving restart and overriding follow-system state; Mica remaining disabled with a reason until the platform reports real support; applied changes surviving a background save failure; and resetting only appearance while preserving language, filters, and column widths. Base-tone preview tests check that all five tiles render a non-empty preview inside their tile and the settings page in both languages at 100/125/150/200% scale. Accessibility checks verify readable option names, disabled reasons, keyboard operation, the settings page, title-bar theme control, and high-contrast override. Motion checks cover page transitions across full/reduced/off (clipped 10 px direction shift and fade, reduced fade only, immediate off, fresh entrance on re-entry, no frame requests after settling apart from the tab list's one-shot tab-stop refresh), modal entrance for dialogs across full/reduced/off, damped wheel scrolling with bounded backlog and no frame requests after settling, and installed/leftover row entry and exit for built rows only, with removed rows leaving no duplicate hitbox and all animation state dropped after settling. The Windows/MSVC debug-driver check switches into and out of Settings and reopens it without the stack overflow that previously occurred on the first settings render. The same real debug-driver run exercises top navigation, theme, base tone, accent, material, motion, and language changes, custom pickers, header-click sorting, quick search, and a three-line wheel notch moving the installed list 100 px and settling, rapid wheel input accumulating without backlog, reversed input turning back from the current offset, and consecutive settled screenshots differing only by the focused search caret.
- `UNIS_LANG=en` sets the default interface language when no saved language preference exists; unset or unrecognized values use zh-CN; title-bar language and theme buttons and settings-page changes save and restore on next launch (theme "follow system" reacts to Windows appearance changes).
- Interface step files live in `tools/unis-probe/steps/*.json` (format and state fields in `tools/unis-probe/README.md`, layout following Argus): fictional fixture, window size, action sequence, waits, task/review assertions, and deterministic capture names. The general probe binary is not built yet, so headless GPUI tests remain the executable validation path for interaction state; the JSON scenarios are the shared specification and manual checklist.
- Appearance baselines in `docs/screenshots/appearance-motion/` are generated by the ignored `unis-ui` test `render_appearance_screenshots`: it renders unis's own GPUI windows with `Window::render_to_image`, fictional fixtures, an in-memory settings backend, and injected deterministic `SystemAppearance` snapshots. They cover Chinese and English, 100/125/150/200% scale, custom colors, appearance reset, high contrast, reduced/off motion, Windows 10 solid fallback, the UI state when real Mica support is reported, the grouped settings page, the General, Uninstall & cleanup, Safety, and Diagnostics categories, the base-tone preview row, the installed list, and the System components tab, plus fictional Cleanup leftovers/broken-reference/runtime workspaces, the populated History timeline, and the About page collapsed with its release notes and license notices expanded. The settings captures show the Arke-style three theme preview cards, circular accent swatches, five miniature base-tone surface preview cards, compact material/motion chips, labeled custom color fields revealed only while a custom color is selected, and plain right-aligned current values. Run `$env:UNIS_SCREENSHOT_DIR = (Join-Path $PWD 'target\appearance-screens-test'); cargo test -p unis-ui --locked render_appearance_screenshots -- --ignored --nocapture` from the repository root (Cargo runs tests with the crate directory as the working directory, so an absolute output path avoids writing under `crates/ui/target`), review the output, then replace the committed baselines. Injected snapshots exercise capability and fallback presentation, not a live DWM backdrop; the registered real-system query test covers Windows signal reads, and actual Mica rendering still requires a visual check on supported Windows 11 hardware.
- Details pane covers copying full install location, uninstall command, and quiet uninstall command with readable names, and hiding copy buttons when values are empty; the minimum-layout scenario also checks that the sum of the five displayed column widths does not exceed the list width and each column stays at or above its minimum width.
- Cache slimming tests cover the details-pane **Clean cache…** confirmation (no notice or cleanup before confirmation), cancelling without changes, backup and permanent modes, configuration folders included only when the plan opts in, protected user data staying excluded, task outcomes with **View backups** or failure copy, and the confirmation fitting at 100–200% scale.
- Local visual check: after `cargo build -p unis --features driver`, start the debug build with `GPUI_KIT_DRIVER=stdin`, `GPUI_KIT_DRIVER_SIZE=1200x760`, `UNIS_SANDBOX_ROOT=target\ui-sandbox`, and send `wait`, `click`, `resize`, `drag`, `screenshot`, `quit` driver commands on stdin. `driver` only works in builds with debug assertions; release builds ignore it. `UNIS_SANDBOX_ROOT` only redirects settings, icon cache, backups, and IPC, not the installed-list source; screenshots captured against the real list contain local machine info and must stay under `target/` for local viewing only, never committed or pasted into docs or Issues; scenarios and documentation screenshots use fictional data.
- Capture only unis's own window; software rendering in CI without a GPU may allow fixed tolerances.
- Visual changes include before/after screenshots noting theme, scale, language, and window size.

### Performance

`crates/app/examples/perf.rs` measures synthetic fixtures in release builds and outputs a JSON report (`schema: 1`, `profile: synthetic-release`):

- CLI first launch (`unis --version` first sample, usually cold cache right after build) and warm launch (median of later samples)
- 5000 synthetic installed entries mapping load, query, and sort time
- 10000-file leftover snapshot capture and preview build time in a temp directory
- 200-file quarantine backup and restore time

Fixture sizes are recorded in the report's `fixtures`. `.github/perf/budgets.json` holds millisecond budgets and fixture sizes; `.github/perf/baseline.json` holds a Windows 11 x64 dev-machine reference baseline for comparison only, not enforcement. `scripts\check-perf.ps1` validates report and budget schema, profile, and fixture sizes, compares each metric against budgets, exits non-zero on overrun, and can append a Markdown table via `-SummaryPath`.

- Local comparison: build release as in "Common commands", run the perf tool, then run `scripts\check-perf.ps1`; reports default to `target\perf-report.json` (ignored).
- Refresh the baseline: rerun the perf tool and copy `fixtures` and `metrics` from the report into `.github/perf/baseline.json`, updating `recorded_on` and `environment`.
- Adjust budgets: edit only `.github/perf/budgets.json` and explain why in the commit message; update its `fixtures` when fixture sizes change.
- Budgets leave several times the local baseline margin to absorb CI runner variance; the 5000-entry load budget matches the 1-second acceptance criterion in [scope.md](scope.md). Investigate environment noise first before optimizing or adjusting budgets.

## Code conventions

- Comments explain why, not what; identifiers, logs, and test names are in English.
- Each `unsafe` block does one operation and documents its invariants with `// SAFETY:`.
- Do not add `mod.rs`; use `parking_lot` for locks; never commit `todo!`, `dbg!`, or debug `println!`.
- `unis-core` does not depend on `windows`, `gpui`, or `unis-app`; `unis-ui` does not depend on `unis-platform`.
- Platform capabilities never return fake success; failures carry an error type and reason, converted to user copy by the app layer.

## GPUI and upstream

- Lock GPUI / `gpui-kit` versions; upgrade separately from features.
- When a patch is required, place the upstream copy in `third_party/`, export changes as patch files, and verify with `cargo xtask gpui-patches check` (following Arke's `third_party/README.md`).
- Handle GPUI Windows platform issues (IME, DPI, frame scheduling, accessibility) in the patch set rather than scattering them through business code.

## CI and workflows

- `ci.yml`: on PRs and main, install the pinned analysis tools, then run fmt, `typos`, clippy, tests, `cargo audit`, and `cargo deny`.
- `smoke.yml` (manual or nightly): install the pinned Inno Setup 6.7.4 compiler, build two package versions on a disposable Windows environment, and run `scripts\smoke-install.ps1` to verify silent install, uninstall entry and files, settings/backup preservation on overwrite install, silent uninstall cleanup with backups kept, and the portable build writing no uninstall entry.
- `perf.yml` (manual or nightly): build release, run the `unis-app` `perf` example for synthetic fixture reports, then compare with `.github/perf/budgets.json` via `scripts\check-perf.ps1`; fail on overrun and write the results table to the job summary.
- Later add machine tests and UI smoke to nightly/manual workflows.
- `release.yml`: on a `v*` tag verify the tag and workspace version, run full checks, build x64 (later ARM64), verify checksums and reported version, run the performance budget and install/uninstall smoke, then upload the package and publish the GitHub Release; `workflow_dispatch` runs only the package job and uploads an artifact. Details in [releasing.md](releasing.md).
- Pin workflow actions to commit SHAs; only the release job has write permission.
