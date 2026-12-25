# Architecture

## Principles

- Clear layers with one-way dependencies: domain logic depends on neither UI nor Win32
- All OS calls live in the platform layer and can be replaced with fakes for tests
- The UI thread does no IO; large lists use snapshots and indices instead of copying every frame
- Destructive operations (deletion, elevation) are orchestrated only in the app layer and obey [safety.md](safety.md)
- One executable provides both GUI and CLI, sharing the same use cases

## Crate plan

| Crate | Responsibility | Dependencies |
| --- | --- | --- |
| `unis-core` | Domain models (installed app, uninstall plan, leftover item, backup manifest, job state), UninstallString parsing, leftover rules, snapshot diffing, plan generation; pure logic with no UI or OS dependencies | none |
| `unis-platform` | Win32/WinRT wrappers: registry (including 64/32-bit views), MSI, Shell icons, shortcuts, processes and Restart Manager, filesystem, elevation launch, named pipes/temp-file IPC; exposes traits and fakes for tests | `unis-core` |
| `unis-app` | Use-case orchestration: enumeration, uninstall job state machine, leftover scanning, backup/restore, task queue (progress, cancellation), settings, elevation routing; defines ports | `unis-core`, `unis-platform` |
| `unis-ui` | GPUI views, components, theme, keyboard and focus; reads app state and sends commands only | `unis-app`, `unis-core` |
| `unis-cli` | Argument parsing, JSON output, exit codes; calls `unis-app` use cases | `unis-app`, `unis-core` |

Dependencies only flow downward: `core ← platform ← app ← ui/cli`. `unis-ui` never calls `unis-platform` directly; `unis-core` does not depend on `windows`, `gpui`, or `unis-app`.

## Process and privileges

- The main process starts with regular privileges, does not auto-elevate, and installs no resident service.
- Operations needing administrator rights (running an elevated uninstaller, deleting HKLM/protected directories, restoring into protected directories) are turned by the app layer into **allow-listed requests** and launch `unis.exe --elevated <request file>` via `ShellExecuteExW`'s `runas`.
- The elevated child reads the request file and validates protocol version, app id, and operation type; for uninstall it re-enumerates the registry and rebuilds the command, allowing only machine-scope HKLM entries or MSI and accepting no caller-provided command line.
- Elevation requests and results live in `%LOCALAPPDATA%\unis\ipc\` with random names opened with `create_new`, size limits, and deletion after execution; the caller waits for the child and verifies its result.
- The main process and elevated child share no memory or single-instance state.

## Data flows

- **Enumeration**: background threads call the platform layer to read the registry and MSI, producing an immutable `Arc<[InstalledApp]>` snapshot; the UI holds only indices, filters, and sorting state.
- **Uninstall job**: state machine `Queued → Preparing → Elevating (if needed) → Running → WaitingExit → Done / Failed / Cancelled`; each state change is sent to UI and CLI as an event. While waiting for the uninstaller exit, an observer polls the cancellation signal; cancellation only stops waiting and does not terminate the started uninstaller, marking the result `WaitCancelled` (CLI exit code `1602`).
- **Leftover scan**: build targets from an app entry (install directory, shortcuts, registry keys, etc.) or, for an already-uninstalled app, from the supplied name or registry id → rule matching + before/after uninstall snapshots → classify as safe to clean / needs review / protected → preview → backup → delete → verify → report. Name-derived file, shortcut, software-key, and uninstall-key candidates stay in "needs review". A global scan instead starts from top-level folder names discovered by `LeftoverLocationDiscovery` under the allow-listed install and app-data locations (read-only, no recursion, no reparse traversal); `unis-core` filters out system containers and names owned by installed apps, then feeds each remaining orphan name through the same name scan plan so every resulting candidate is a name match under "needs review".
- **Backup/restore**: `unis-app` normalizes and deduplicates targets and checks occupancy, then the `BackupStore` port writes to quarantine; each item is first placed in `.staging-<id>` and verified by read-back, and the manifest is written and atomically renamed to a published backup only after everything succeeds. The cleanup use case reports stages (occupancy check, capture, manifest write) and completed counts via `CleanupObserver`, polling cancellation before and after occupancy checks, between targets, and inside file hash/copy and registry read loops. On cancellation, captured targets in staging are rolled back and the cancellation phase, completed count, and rollback completeness are returned; if rollback is incomplete the staging directory is preserved. Cancellation arriving after the backup is published does not undo the published backup. Restore first validates the manifest, target boundaries, payload hashes, and all target conflicts, then replaces items one by one and reads them back; the app layer returns a conflict error when conflicts exist without confirmation.
- **Permanent cleanup**: when the user explicitly disables backup, `unis-app` runs the same normalization and occupancy checks, then calls the `DirectDeleteStore` port instead of `BackupStore`. The platform implementation reuses the same target validation, skips missing targets, preflights file trees for reparse points and delete access, and emits deletion progress. Cancellation stops between targets and reports the already-deleted count as irreversible; partial failures report deleted and skipped counts instead of pretending rollback.
- **CLI scan and restore**: `unis-cli` only handles arguments, output, and exit codes. `uninstall` captures a read-only baseline snapshot before launching the uninstaller after confirmation, then on success (including reboot required) captures the post-uninstall snapshot with the same plan and diffs them, outputting a leftover summary alongside the result without ever cleaning automatically; an unavailable baseline falls back to a standalone scan, and a scan failure does not change the uninstall exit code. `scan` calls `unis-app` scan and cleanup use cases (installed apps reuse the snapshot plan; uninstalled targets generate candidate plans by name or registry app id, keeping name matches as "needs review"; `--global` runs the global scan and reports every result as "needs review"); `restore` calls `prepare_restore`/`restore_backup`, without duplicating backup or classification logic.
- **GUI flow**: `unis-ui` runs uninstall, leftover scanning, backup, restore, and deletion in the background via the `AppActions` port; the UI thread only maintains state and renders. Before uninstall it captures a read-only baseline in the background, and after success captures a post-uninstall snapshot with the same plan and shows the comparison summary in the leftover preview; a failed or missing baseline falls back to a standalone scan. **Scan leftovers** opens a dialog for the name or registry id of an already-uninstalled app and shows the same preview after the background scan; the dialog also offers **Scan this PC**, which runs the global scan in the background and shows its review-only preview. Clicking clean refreshes the leftovers in the background with the same source before showing the cleanup confirmation—the saved pre-uninstall baseline for post-uninstall scans, a name lookup for manual scans, or another global scan for global results. The refreshed preview replaces the previous session, drops vanished items, preserves the user's explicit choices for surviving items, and opens confirmation only when something remains selected; an empty result shows an informational no-leftovers notice without invoking cleanup, while a refresh failure keeps the previous preview with a retryable warning and never starts cleanup. Uninstall stages (baseline capture, preparing, elevation, waiting exit) and the process PID flow from background to UI via an event channel to update the progress dialog; the UI does not poll. The progress dialog can cancel waiting; the background wait loop polls the cancel flag, and cancellation yields `WaitCancelled` without triggering a leftover scan. Cleanup stages (occupancy check, move to quarantine, manifest write) and completed counts flow through the same event channel into the cleanup progress dialog, which can be cancelled; while cancelling, buttons are disabled and Esc does not close it. A cancelled cleanup returns to the leftover preview explaining whether it was rolled back, incomplete, or already published, without refreshing the backup list. Uninstall, cleanup, overwrite restore, and backup deletion all run only after explicit confirmation; successful uninstall or cleanup refreshes the list and backup state.
- **Interface settings**: on startup, `%APPDATA%\unis\settings.json` (or `<sandbox>\settings.json` with `UNIS_SANDBOX_ROOT`) is read in the background and applied to language, theme, system-component visibility, and column widths; settings changed by the user before the read completes are not overwritten by stale results. Changes are saved serially in the background via the app layer; resetting to defaults deletes the settings file; save failures only show an error and keep the session state.
- **Self-uninstall**: `unis-platform` resolves sandboxed or `%APPDATA%`/`%LOCALAPPDATA%` unis-owned locations, verifies targets belong to those roots, pre-checks regular files/directories and reparse points, then cleans settings, cache, logs, and IPC while keeping quarantine backups; a sibling regular file `unins000.exe` marks an installed build. `unis-app` exposes use cases to clean owned data, detect, and launch the Inno uninstaller; `unis-cli` orchestrates confirmation, `--quiet`, `--dry-run`, `--json`, and exit codes via `--uninstall`. The installer's `[UninstallRun]` calls `unis.exe --uninstall --quiet` before removing program files.

## Platform layer notes

- Registry: explicitly distinguish `KEY_WOW64_64KEY` / `KEY_WOW64_32KEY` and `WOW6432Node`; read both HKCU and HKLM.
- MSI: enumerate machine, per-user managed, and per-user unmanaged contexts visible to the current user, including only installed products; the app layer merges by ProductCode and registry entry, preferring machine scope.
- Uninstall strings: distinguish EXE and MSI (ProductCode); parse quotes, arguments, and silent switches.
- Occupancy detection: register directory files with Restart Manager in batches and bisect on query failure, isolating unreadable files; supplement directory occupancy with DELETE-access handle probes; do not follow reparse points; bound entries, depth, and time per scan; unchecked, truncated, or failed states stay "unknown" with a reason; registry keys are marked not applicable.
- File deletion: `\\?\` long paths; reparse points delete only the link itself; clear read-only attributes first; collect failures and continue.
- Quarantine backup: default `%LOCALAPPDATA%\unis\backups\<id>\` (or `<sandbox>\backups\` with `UNIS_SANDBOX_ROOT`); same-volume files and directories are renamed directly, cross-volume ones are copied with SHA-256 verification before deleting the source; if the source cannot be deleted, the complete quarantine copy is kept and the manifest published. Directory traversal rejects reparse points and bounds entries and depth; the manifest records original path, kind, size, hash, time, and stored relative path.
- Registry backup: capture the key tree and values into JSON metadata and generate a UTF-16LE `.reg` export; restore rebuilds only from structured metadata and verifies by read-back, never invoking external `reg.exe`. Backup size is checked against both estimated and actual limits before writing.
- Backup validation: reading a manifest validates ID, entry stored paths, payload hashes, and `.reg`/JSON consistency; restore rejects protected paths, out-of-bound targets, targets inside quarantine, and reparse points; corrupt or tampered backups are excluded from listing and restore.
- Permanent deletion: reuses backup target validation and recursive reparse/delete-access preflight without staging; removes only selected targets, skips vanished targets, and reports permanent cancellation or partial-failure counts.
- Interface settings: `settings.json` is limited to 64 KiB; reads tolerate errors per field and clamp column widths, falling back to defaults for corrupt data, invalid fields, or oversize files; saving writes a sibling temp file, syncs, then atomically replaces, rejecting non-regular files and reparse points; reset idempotently deletes the file.
- Self-uninstall: targets may only be direct children of the sandbox root or `%APPDATA%\unis` / `%LOCALAPPDATA%\unis`; pre-check and reject reparse points, link children, and non-regular files; only clean settings, cache, logs, and IPC, keeping backups; the Inno uninstaller must be a sibling regular file `unins000.exe`.
- Icons and shortcuts: Shell API / COM, decoded on background threads, deduplicated by content and cached.
- No WMI; query failures stay "unknown" with a reason rather than inventing data.

## GPUI strategy

- Start with `gpui-kit` (Apache-2.0), version locked; do not depend directly on GPUI internals in business code.
- Fork only when GPUI must be changed: place it in `third_party/`, keep changes as patch files, and check them with `cargo xtask gpui-patches check` (following Arke's approach).
- Theme tokens and shared components live in `unis-ui`; views do not hard-code colors or sizes (see [design.md](design.md)).
- Large lists are virtualized; table rows are reused; `render` does not build state copies for comparison only.

## Test boundaries

- Parsing, rules, manifests, diffs, and state machines are covered by pure unit tests in `unis-core`.
- Platform capabilities are injected via traits; tests use in-memory registries, temporary directories, fake processes, and fake elevation.
- Real-system behavior lives only in `#[ignore]` machine tests and disposable-environment smoke runs; tests never write real user files or the real registry.

## References

Specific choices taken from Argus/Arke are in [references.md](references.md).
