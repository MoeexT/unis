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
- Directories or registry keys outside the allow-list; items whose ownership cannot be determined are marked "needs review" and never cleaned automatically

## Backup and restore contract

Backup is the default cleanup mode. Permanent deletion without a backup is available only as an explicit opt-in described below.

- Before deleting files: move them into quarantine (same-volume rename; cross-volume copy, verify SHA-256, then delete the source), and record original path, kind, size, hash, and time in the manifest; paths containing reparse points are rejected for backup.
- Before deleting registry entries: export `.reg` and JSON metadata; restore rebuilds and verifies only from structured JSON metadata and never executes external commands.
- Backups are first written to a `.staging-<id>` staging directory; only after all targets complete and the manifest is verified is it atomically renamed to a published backup. Any failure rolls back moved sources and removes the staging directory, never leaving a half-written backup; the backup flow never degrades to direct deletion.
- The GUI refreshes the leftover scan before showing cleanup confirmation, even when the preview came from the in-memory scan cache, removing vanished items from the preview while keeping choices for items that still exist. If a target disappears after confirmation, or during CLI cleanup, skip it and continue with the rest; if all selected targets are gone, do not create an empty backup, do not report failure, and report that there is nothing to clean.
- Cleanup progress can be cancelled before the backup is published, during occupancy checking, moving into quarantine, and writing the manifest. With nothing moved yet it stops directly; with items in staging it rolls back moved items and removes staging, leaving no partial backup; incomplete rollback preserves staging and reports it truthfully instead of pretending restoration. If cancellation arrives after the backup is published, the completed backup is not undone and is reported as success.
- Reading backups rejects tampered manifests, payload hash mismatches, invalid stored paths, and out-of-bound targets; corrupt backups never appear in listings and cannot be restored.
- Restore validates the manifest, payload, target boundaries, and all target conflicts up front; existing original paths require explicit overwrite confirmation, with the conflict check completing before any modification; each restored item is verified by hash or registry read-back.
- Backups are kept until the user removes them; deleting a backup may only remove a valid backup directory inside quarantine.
- Every batch deletion must show a preview first; the CLI requires explicit `--yes` confirmation; `--dry-run` only prints the plan.
- CLI `scan` selects only "safe to clean" items by default; `--include-review` explicitly selects "needs review" items; non-interactive cleanup needs `--yes`, interactive terminals accept typed confirmation, and rejection/cancellation returns exit code `1602`; `scan --dry-run` modifies no files or registry.
- CLI `restore` validates the manifest, payload, target boundaries, and conflicts before any modification; when targets already exist without `--overwrite`, nothing is changed and exit code `183` is returned; `--dry-run` only outputs targets and conflicts.
- Previews group items as "safe to clean / needs review / protected"; safe items are selected by default, needs-review items are not, and protected items cannot be selected.
- Scanning an already-uninstalled app may derive candidates from the supplied name or registry id: files, shortcuts, registry keys and startup values, file associations, COM registrations, services, and scheduled tasks. Discovery is read-only and bounded; it enumerates uninstall entries, services, Run/RunOnce values, Applications and class keys, and COM server registrations with caps on terms, inspected keys, and values. Every name-derived candidate remains "needs review" and requires explicit user selection before cleanup.
- A global scan (`Scan this PC` in the GUI, `unis scan --global` in the CLI) only reads top-level folder names under the allow-listed install and app-data locations plus uninstall registry subkey names; it does not delete anything, recurse while discovering names, or follow reparse points. Names owned by installed apps, known system containers, hidden or `$` items, GUIDs, and SIDs are excluded before planning. Each remaining name goes through the same name-match rules and bounded read-only registry search, and scheduled task paths are snapshotted as files, so every discovered candidate stays "needs review" and is not selected by default. For the registry search, a global scan uses only each full discovered name and its compact form, without splitting vendor names into broad tokens or adding every planned path, so registry matches stay specific and fit the bounded term budget; exact-name scans keep token expansion and planned path terms. The bounded registry search is not exhaustive; leftovers whose names no longer appear in any of those sources still need an exact name scan. Global plans check whether discovered registry candidates and startup values exist without recursively snapshotting every descendant, and unreadable filesystem entries are skipped rather than failing the whole read-only scan.
- All leftover scans are read-only and cancellable. Cancellation is checked while enumerating folders and registry keys, while building scan plans and capturing file and registry snapshots, and between phases; a cancelled scan returns no partial result and never starts cleanup. Cancelling an initial scan or a post-uninstall scan reports the reached phase in the workspace and leaves cache and previous results untouched; cancelling **Rescan** or the pre-cleanup refresh keeps the previous preview, its selection, and the cache, with an explanation that nothing changed. The scan dialog presents **Scan this PC** as the primary action and keeps exact-name scanning as a secondary option. Hiding a running task into the task strip stops only that view; it never cancels the scan.
- Cached scan results in the GUI are a convenience for review only and live in memory for the current window session. They never authorize deletion: every cleanup runs a fresh backend scan first, shows confirmation from the refreshed result, and clears the cache after cleanup, uninstall, or restore. Reopening a cached scan resumes the parked review with its explicit selection and scroll position; an explicit **Rescan** preserves both selected and cleared choices for surviving items. A successful cleanup removes the parked review so cleaned targets cannot be revisited.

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
- Capture a read-only baseline snapshot before uninstall; on success (including reboot required) capture the post-uninstall snapshot with the same plan and diff them for the leftover preview and CLI summary.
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

## Elevation boundary

- The main process never auto-elevates and never stays running as administrator.
- The elevated helper accepts only allow-listed operations: run a specified uninstall command, delete/restore specified paths, write/delete specified registry keys.
- The helper validates operation type, arguments, and paths from the caller; arbitrary shells, scripts, and unregistered operations are rejected.
- Elevation logs record only operation type, result, and error code, never credentials or sensitive command-line parameters.

## Privacy and logs

- No telemetry, no online lookups, no uploading of program lists.
- Logs never include user names, machine names, full user-directory paths, or file contents by default; paths in error messages are redacted by rule.
- Passwords and other sensitive parameters in uninstall commands are never logged.
- Repositories, Issues, screenshots, and test fixtures contain no real user information; example data uses fictional names such as Contoso.
