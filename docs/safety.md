# System changes and safety boundaries

This page is unis's promise to users: what it changes, what it deletes, how it backs up and restores, and where privilege boundaries lie. Implementation and tests follow it.

## Locations unis writes itself

| Location | Content | When written | How removed |
| --- | --- | --- | --- |
| `%APPDATA%\unis\settings.json` | Interface language, theme, base tone, accent color, window material, motion level, legacy system-component visibility value, column widths | When the user changes settings on the Settings page or title bar | Appearance-only reset, reset all settings, or self-uninstall |
| `%LOCALAPPDATA%\unis\logs\` | Diagnostic logs (user paths and account names stripped, size-rotated) | At runtime | Self-uninstall |
| `%LOCALAPPDATA%\unis\cache\` | Icon and program-directory cache | During enumeration | Deletable at any time; removed on self-uninstall |
| `%LOCALAPPDATA%\unis\backups\<id>\` | Pre-cleanup file quarantine and registry exports | Before cleanup | Deleted or restored by the user in the interface |
| `%LOCALAPPDATA%\unis\ipc\` | Temporary elevation request/result files | During elevated operations | Immediately after the operation |
| `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{2FB128EA-E184-42FA-B787-C5F180EC001A}_is1` (HKLM equivalent for all-users installs) | Installed-build uninstall entry | At install time (installed build) | At uninstall |
| Start Menu shortcut | Launches unis | At install time (optional) | At uninstall |

Outside these locations unis writes no registry entries, services, or drivers; uninstall restores whatever registry keys and values should be restored.

Appearance and motion settings never change Windows configuration. Reading the system theme, accent color, transparency, animation preference, high-contrast palette, and material capability is read-only; Mica changes only unis's own window surface, and unavailable or accessibility-overridden choices fall back to an opaque, readable window without rewriting the user's saved preferences.

## Allowed cleanup scope

Leftover cleanup may only target the following sources, and every item must come from the current uninstalled app's entries or an explicit user-confirmed selection:

- `InstallLocation` recorded in the registry, not inside a protected path
- Directories under `%ProgramFiles%`, `%ProgramFiles(x86)%`, `%ProgramData%`, `%LOCALAPPDATA%`, `%APPDATA%` belonging to the app
- Start Menu and Desktop shortcuts pointing to the app's executable
- The app's uninstall key, software keys, and file-association/COM keys that clearly point to its install paths
- Software and uninstall registry keys, startup values, file associations, COM registrations, services, and scheduled tasks named after or clearly pointing to an already-uninstalled app; name-derived candidates are always marked "needs review"
- Services/startup entries/scheduled tasks created by the app itself (identify and clean only; no management pages)

The following paths and operations are **always rejected**, and tests must cover them:

- Drive roots, `%SystemRoot%`, `System32`, `SysWOW64`, and the `Program Files` root itself
- User profile roots, `Documents`, `Desktop`, `Downloads`, and other user folders themselves
- Paths containing any reparse point (junction/symlink); reparse points delete only the link itself, never entering the target
- Directories or registry keys outside the allow-list in the default flow; items whose ownership cannot be determined are marked "needs review" and never cleaned automatically. Non-allow-listed custom paths and system components become removable only after the user explicitly enables the corresponding high-risk opt-in, never pre-select them, keep backup enabled by default, and require a separate danger confirmation.

**Tiered high-risk opt-in**: structural OS root protections and reparse-point prohibitions remain unconditional and cannot be disabled. The opt-in controls in Settings are off by default; guided force removal names the affected custom path or system component, explains the risk, and requires explicit confirmation before execution.

## Backup and restore contract

Backup is the default cleanup mode. Permanent deletion without a backup is available only as an explicit opt-in described below.

- Before deleting files: move them into quarantine (same-volume rename; cross-volume copy, verify SHA-256, then delete the source), and record original path, kind, size, hash, and time in the manifest; paths containing reparse points are rejected for backup.
- Before deleting registry entries: export `.reg` and JSON metadata; restore rebuilds and verifies only from structured JSON metadata and never executes external commands.
- Backups are first written to a `.staging-<id>` staging directory; only after all targets complete and the manifest is verified is it atomically renamed to a published backup. Any failure rolls back moved sources and removes the staging directory, never leaving a half-written backup; the backup flow never degrades to direct deletion.
- Fresh leftover previews (newly completed manual, association, global, post-uninstall, or explicitly rescanned reviews) open cleanup confirmation directly without running a redundant full rescan; cached previews (reopened via **View last results**), reviews resumed after being parked over the staleness threshold, or reviews returned from a cancelled/failed cleanup first run a fast selected-targets verification (`verify_selected_leftovers`), dropping vanished items and rechecking reparse/protection status while preserving choices for items that still exist. If a target disappears after confirmation, or during CLI cleanup, skip it and continue with the rest; if all selected targets are gone, do not create an empty backup, do not report failure, and report that there is nothing to clean.
- Cleanup progress can be cancelled before the backup is published, during occupancy checking, moving into quarantine, and writing the manifest. With nothing moved yet it stops directly; with items in staging it rolls back moved items and removes staging, leaving no partial backup; incomplete rollback preserves staging and reports it truthfully instead of pretending restoration. If cancellation arrives after the backup is published, the completed backup is not undone and is reported as success.
- Reading backups rejects tampered manifests, payload hash mismatches, invalid stored paths, and out-of-bound targets; corrupt backups never appear in listings and cannot be restored.
- Restore validates the manifest, payload, target boundaries, and all target conflicts up front; existing original paths require explicit overwrite confirmation, with the conflict check completing before any modification; each restored item is verified by hash or registry read-back.
- Backups are kept until the user removes them; deleting a backup may only remove a valid backup directory inside quarantine.
- Every batch deletion must show a preview first; the CLI requires explicit `--yes` confirmation; `--dry-run` only prints the plan.
- CLI `scan` selects only "safe to clean" items by default; `--include-review` explicitly selects "needs review" items; non-interactive cleanup needs `--yes`, interactive terminals accept typed confirmation, and rejection/cancellation returns exit code `1602`; `scan --dry-run` modifies no files or registry.
- CLI `restore` validates the manifest, payload, target boundaries, and conflicts before any modification; when targets already exist without `--overwrite`, nothing is changed and exit code `183` is returned; `--dry-run` only outputs targets and conflicts.
- Previews group items as "safe to clean / needs review / protected"; safe items are selected by default, needs-review items are not, and protected items cannot be selected.
- In-place cache slimming (details-pane **Clean cache…**) only targets direct children of the app's `%LOCALAPPDATA%` / `%APPDATA%` folders that semantic classification marks as caches, logs, or crash dumps; configuration folders are selected only when configuration reset is enabled in Settings, and suspected user data or saves are always protected and never selectable. Confirming follows the normal cleanup contract: quarantine backup is the default, permanent deletion requires clearing the backup checkbox and a separate danger confirmation, occupancy and reparse-point checks still apply, and every completed or permanent run is recorded in History.
- Scanning an installed or already-uninstalled app derives bounded, read-only candidates from the app's name, publisher, install location, icon/uninstaller path clues, or registry id: files (including 1–2 level `Vendor\Product` directories under allow-listed install and app-data roots without following reparse points and without targeting shared vendor containers themselves), shortcuts (including 2-level Desktop and Start Menu `.lnk` discovery resolved read-only via `IShellLinkW` with `STGM_READ` and `SLGP_RAWPATH` without calling `Resolve`), `HKCU/HKLM\Software` (64/32-bit, 1–2 levels skipping protected system subtrees), uninstall entries, services, Run/RunOnce values, Applications and file-association classes, COM server registrations, and scheduled tasks (including 2-level `%SystemRoot%\System32\Tasks` XML `<Command>`/`<Arguments>` inspection skipping the `Microsoft` subtree and files over 64 KiB). Discovery normalizes compact forms, version/architecture suffixes, and trailing Roman/Arabic numerals (`1..=10`), and enforces caps on terms, inspected directories, keys, and values. Shortcuts and scheduled tasks whose resolved target/command lives inside a registered install location earn `VerifiedAssociation` during app/post-uninstall scans; every name-, vendor-, or observation-derived candidate remains "needs review" and requires explicit user selection before cleanup.
- Interactive target location (picking a window/popup on screen, dropping a `.lnk`/`.exe`/folder onto unis, or selecting from open windows) is strictly read-only: it never injects hooks, never terminates processes, never sends messages or clicks through to target windows, never logs window titles, paths, or arguments, and refuses to offer cleanup scans for Windows system hosts or protected system directories (such as `System32`, `SysWOW64`, `explorer.exe`, `rundll32.exe`, `svchost.exe`, or `EdgeWebView`).
- A global scan (`Scan this PC` in the GUI, `unis scan --global` in the CLI) reads top-level folder names under the allow-listed install and app-data locations, uninstall registry subkey names, and up to 16 deduplicated names from recent successful uninstall receipts; it deletes nothing, never recurses while discovering names, and never follows reparse points. Failed, cancelled, timed-out, or receipt-less uninstall attempts do not contribute hints. Names owned by installed apps, known system containers, generic non-app folder nouns (such as `cache`, `logs`, `data`, `config`, `bin`), hidden or `$` items, GUIDs, and SIDs are excluded before planning. Each remaining name goes through the same name-match rules and bounded read-only registry search, and scheduled task paths are snapshotted as files, so every discovered candidate stays "needs review" and is not selected by default. For the registry search, a global scan uses only each full discovered name and its compact form (at least 4 characters), without splitting vendor names into broad tokens or adding every planned path, so registry matches stay specific and fit the bounded term budget; exact-name scans keep token expansion and planned path terms. The bounded registry search is not exhaustive; leftovers whose names no longer appear in any of those sources still need an exact name scan. Global and standalone scans check whether discovered filesystem roots, registry candidates, and startup values exist using bounded summary walks, and unreadable filesystem entries are skipped rather than failing the whole read-only scan.
- All leftover scans are read-only and cancellable. Cancellation is checked while enumerating folders and registry keys, while building scan plans and capturing file and registry snapshots, and between phases; a cancelled scan returns no partial result and never starts cleanup. Cancelling an initial scan or a post-uninstall scan reports the reached phase in the workspace and leaves cache and previous results untouched; cancelling **Rescan** or the pre-cleanup refresh keeps the previous preview, its selection, and the cache, with an explanation that nothing changed. The Cleanup page's fixed tool rail presents **Scan leftovers** with **Scan this PC** as the primary action and exact-name scanning as a secondary option; only the active workspace result list scrolls. Hiding a running task into the task strip stops only that view; it never cancels the scan.
- Cached scan results in the GUI are a convenience for review only and live in memory for the current window session (empty 0-leftover results are never cached). They never authorize deletion without backend verification: cached or stale reviews run a fast selected-target verification before confirmation, whereas freshly completed scans transition straight to confirmation (and both still skip vanished targets safely at execution time), and the cache is cleared after cleanup, uninstall, or restore. Clicking **Scan by exact name** always runs a fresh backend scan (preserving any explicit selection on a parked review for the same target), while **View last results** explicitly reopens a non-empty cached PC scan; an explicit **Rescan** preserves both selected and cleared choices for surviving items. A successful cleanup removes the parked review so cleaned targets cannot be revisited.

## Broken-reference cleanup

- Broken-reference scans stay read-only and report only missing targets on fixed local volumes; offline, removable, and network-volume entries remain skipped. Cleanup accepts only actionable, non-empty fixed-local entries, rechecks that each target is still absent immediately before changing anything, and skips references that became valid again.
- User PATH scanning trims matching quotes around entries before checking them, and unresolved `%NAME%` placeholders are skipped instead of being reported as broken because the variable may be defined only in another logon session.
- Registry targets are derived from the candidate kind and source and validated again before cleanup: Shell verbs are limited to the known `HKCU\Software\Classes\*\shell`, `Directory\shell`, and `Directory\Background\shell` command trees with safe single-segment verb names; URL handlers require a valid scheme and cannot target the reserved `Directory` class; firewall entries are limited to named values under `HKLM\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules`. Malformed, empty, traversal, and out-of-tree targets are rejected without modifying anything.
- Every single or batch cleanup requires explicit confirmation that names the selected count. Backup stays enabled by default; permanent removal requires clearing it and acknowledging that the references cannot be restored by unis. The backup is written as a standard quarantine manifest before any change, including the complete `HKCU\Environment\Path` value when one or more PATH entries are selected. After backup, only registry targets present in that manifest are deleted; targets that vanished before capture are skipped.
- Machine-scope registry targets, including firewall rule values, are backed up or permanently deleted through the one-shot elevated cleanup helper after its normal validation; no resident administrator process is used. If writing the updated user PATH fails after a backup is published, unis attempts to restore PATH from that new backup and reports the failure.
- Permanent broken-reference cleanup removes registry targets first, elevating when required, and updates PATH last so a rejected UAC prompt leaves PATH untouched. Already-present or already-removed references are skipped and reported instead of being treated as failures.
- Under `UNIS_SANDBOX_ROOT`, broken-reference cleanup reads and writes sandbox PATH files and records simulated registry removals under the sandbox root; tests never modify the real registry or user PATH.

## Permanent cleanup without backup

- Direct deletion is never the default. The GUI keeps **Back up selected items before cleaning** checked, and the CLI requires `--no-backup`; both require a separate explicit confirmation that states the deletion cannot be undone.
- Direct deletion uses the same allow-list, protected-path, reparse-point, normalization, occupancy, and skip-missing checks as backed-up cleanup. Existing file trees are preflighted recursively for reparse points and delete access before any selected target is removed.
- Files, shortcuts, and registry entries deleted without a backup cannot be restored by unis. Cancellation stops before the next selected target and reports how many items were already permanently deleted without claiming rollback. If a deletion fails after earlier targets were removed, the failure reports how many items were already deleted and skipped.
- If every selected target has already disappeared, no deletion or backup occurs and the result is "nothing to clean".

## Uninstall execution

- Prefer `QuietUninstallString` (silent) or `UninstallString` (interactive); a silent EXE without `QuietUninstallString` is refused instead of guessing private switches like `/S`. MSI uses `msiexec.exe /x {ProductCode}`, adding `/qn /norestart` when silent.
- Exit codes: `0` success; `3010`/`1641` success with reboot required, explicitly reported; `1602` user cancelled; `1603` failed; anything else failed with the original exit code attached.
- Timeout: wait 30 minutes by default, adjustable via `--timeout`; interactive terminals offer keep waiting, terminate, or move to background; non-interactive calls stop waiting and report that the process may still be running. Never silently kill the uninstaller.
- Cancel waiting: "Cancel waiting" in the interface only stops waiting; it does not terminate the uninstaller or roll back changes already made. The result explains that the waiting-exit phase was reached and the uninstaller may still be running, returns exit code `1602`, and does not auto-scan leftovers.
- Elevation: a one-shot helper is requested only for machine-scope HKLM uninstall entries and MSI. Request files contain only protocol version, app id, and mode; the helper re-reads the registry by id to rebuild the uninstall command and accepts no caller-provided program path or arguments. HKCU entries never elevate through the helper; if their uninstaller itself needs administrator rights, unis refuses and points to Windows Settings. Cancelling UAC is recorded as "user cancelled" with no retry and not as failure.
- Capture a read-only baseline snapshot before uninstall; on success (including reboot required) run bounded post-uninstall incremental discovery, merge any newly discovered name-match roots into the post-uninstall plan, capture the post-uninstall snapshot, and diff against the baseline for the leftover preview and CLI summary.
- A failed baseline capture does not block uninstall and falls back to a standalone leftover scan; failed, cancelled, or timed-out uninstalls do not auto-scan. Automatic scanning only shows results and never auto-cleans; cleanup still requires user confirmation.

## Self-uninstall

- The installed build's uninstall entry is created by Inno Setup; during uninstall the Inno uninstaller first runs `unis.exe --uninstall --quiet`, then removes program files, shortcuts, and the uninstall entry.
- `--quiet` is an internal hook used by the installer: no prompts and no nested Inno uninstaller; it only cleans `settings.json`, `cache`, `logs`, and `ipc` in the uninstaller user's environment; quarantine backups are kept. All-users installs only clean the running uninstaller user's owned data and never delete across users.
- A normal `unis --uninstall` on an installed build detects a sibling regular file `unins000.exe`, asks for confirmation, and launches it; the portable build has no uninstaller, so it only cleans owned data after confirmation and leaves the exe for manual deletion. Non-interactive calls need `--yes`; declining returns `1602`; `--dry-run` only reports the plan; `--json` outputs stable results.
- Self-uninstall validates that every target is a direct child of a unis-owned root and rejects reparse points on roots or children (junction/symlink) and non-regular files, never following links; anomalies fail the operation without crossing boundaries.
- Quarantine backups are never removed by self-uninstall; only explicit deletion in backup management removes them.

## Occupancy detection

- Before cleanup, use Restart Manager to detect file occupancy and supplement with directory handle probes; never terminate processes or restart programs automatically.
- Occupied or unverifiable targets (no permission, timeout, scan limit exceeded) are not deleted automatically; results list occupier processes or the reason for uncertainty; occupied directories without an identifiable process are marked separately.
- Occupancy detection is read-only and changes no files, registry entries, or process state.
- **Guided occupancy recovery**: terminating a locking process requires explicit per-process confirmation with PID, executable path, privilege level, and prominent stability warnings when the process-termination opt-in is enabled; delete-on-reboot uses `MoveFileExW` with `MOVEFILE_DELAY_UNTIL_REBOOT` as a separate opt-in. unis never auto-kills processes or bypasses Windows kernel/PPL protections.

## Elevation boundary

- The main process never auto-elevates and never stays running as administrator.
- The elevated helper accepts only allow-listed operations: run a specified machine-scope uninstall command (`--elevated`), or back up / permanently delete validated leftover or broken-reference targets (`--elevated-cleanup`, re-applying every protected-root, allow-list, target-validation, and reparse-point check inside the helper). Arbitrary shells, scripts, and unregistered operations are rejected, and cancelling UAC records a user cancellation with no retry.
- The helper validates operation type, arguments, and paths from the caller; arbitrary shells, scripts, and unregistered operations are rejected.
- Elevation logs record only operation type, result, and error code, never credentials or sensitive command-line parameters.

## Privacy and logs

- No telemetry, no online lookups, no uploading of program lists.
- Logs never include user names, machine names, full user-directory paths, or file contents by default; paths in error messages are redacted by rule.
- Passwords and other sensitive parameters in uninstall commands are never logged.
- Repositories, Issues, screenshots, and test fixtures contain no real user information; example data uses fictional names such as Contoso.
