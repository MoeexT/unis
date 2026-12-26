# unis

An open-source uninstall utility for Windows 10 and Windows 11, aiming to replace Uninstall Tool in everyday use.

> Status: early development. The native GPUI interface provides an installed-app list, uninstall confirmation and execution, leftover preview and cleanup, quarantine backup management, operation history, ownership lookup, and settings; the CLI supports `list`, `uninstall`, `scan`, `restore`, `history`, `owner`, and `--uninstall` self-uninstall; release scripts produce a portable executable and an Inno Setup installer. Behavior and scope follow `docs/`.

## Current capabilities

- **Installed-app list**: desktop apps from the registry (HKLM/HKCU, 64/32-bit views) and MSI on the **Software** tab, and the current user's Store/MSIX packages on their own **Store apps** tab (frameworks, resource packages, and system packages filtered out), with search, sorting, icons, and details
- **Uninstall**: interactive and silent modes, on-demand elevation, exit codes, and reboot notices
- **Leftover scan**: rule matching plus before/after uninstall snapshots and a global **Scan this PC** scan for orphaned folders and uninstall registry entries; the GUI puts **Scan this PC** first as the primary action and keeps exact-name entry as a secondary option. Scans report phase, location, and item progress and can be cancelled safely: existing results stay unchanged and no partial result is saved. Results cover leftover files, shortcuts, registry keys and values, file associations, COM registrations, services, startup entries, and scheduled tasks; a comparison summary follows a successful uninstall. Scan results are cached for the current window session and can be refreshed with **Rescan**; cleaning always refreshes the scan first so leftovers already removed by the uninstaller disappear instead of causing missing-file errors
- **Backup and restore**: move files into quarantine and export registry entries before cleanup by default, then restore them later; an explicit no-backup option permanently deletes selected leftovers
- **Operation history**: a local timeline of uninstall, cleanup, and restore outcomes; restart-pending uninstalls are rechecked on the next launch, and a cleanup can be restored in full or by selected targets
- **Ownership lookup**: point **Find owner** at a file, folder, or open window to see which installed app likely owns it and why; open that app's uninstall confirmation or review the item as an orphan candidate with the existing leftover scan
- **Store and MSIX apps**: listed on their own **Store apps** tab, separate from desktop software, and managed through Windows Settings — their **Manage in Settings** action opens Apps & features instead of an in-app uninstall
- **CLI**: list, uninstall, scan, restore, history, and owner, with `--json` and silent modes
- **Interface**: GPUI, pure Rust, no WebView; uninstall shows live stages and the process PID with cancellable waiting; scans show live phases, counts, and current location with a cancel button; cleanup shows stages and progress, can be cancelled, and accurately reports restored or preserved staging content; keyboard support, Chinese/English, light/dark themes, and persisted language, theme, system-component/update visibility, and list column widths
- **Delivery**: `scripts/build-release.ps1` produces a single-file portable executable, an Inno Setup 6.7.4+ installer (with uninstall entry and self-uninstall), a license, and a SHA-256 manifest; tagged builds are checked and published as GitHub Releases by the release workflow

## Out of scope

See [docs/wont-do.md](docs/wont-do.md). Service and startup management belongs to [Argus](https://github.com/Ray-lea/Argus); this project focuses only on uninstall-related capabilities.

## Documentation

- [Scope and MVP](docs/scope.md)
- [Roadmap](docs/roadmap.md)
- [Out of scope](docs/wont-do.md)
- [Architecture](docs/architecture.md)
- [System changes and safety boundaries](docs/safety.md)
- [Interface design rules](docs/design.md)
- [Development guide](docs/development.md)
- [Commits and releases](docs/releasing.md)
- [References and trade-offs](docs/references.md)
- [Contributing](CONTRIBUTING.md)
- [Change record format](changes/README.md)

## CLI

```powershell
unis list --json
unis uninstall "Contoso App" --dry-run
unis uninstall "Contoso App" --silent --yes
unis scan "Contoso App" --dry-run
unis scan "Contoso App" --yes
unis scan "Contoso App" --include-review --yes --json
unis scan "Contoso App" --include-review --no-backup --yes
unis scan --global --dry-run
unis scan --global --include-review --yes
unis restore 1700000000-1a2b3c4d
unis restore 1700000000-1a2b3c4d --overwrite
unis restore 1700000000-1a2b3c4d --item 2
unis history
unis history --json
unis owner --path "C:\Program Files\Contoso\Contoso.exe"
unis owner --windows
unis owner --window 4242 --json
unis --uninstall --dry-run
unis --uninstall
unis --uninstall --yes --json
```

`--silent` uses the quiet uninstall command; `--yes` only skips confirmation; `--dry-run` only shows the plan. Both interactive and silent runs distinguish success, reboot required, user cancellation, timeout, and failure. A read-only pre-uninstall snapshot is captured before execution; after success the same plan compares the post-uninstall state and prints a leftover summary (`--json` adds a `leftovers` field), but never cleans automatically, and a failed, cancelled, or timed-out uninstall does not scan. The default uninstaller wait is 30 minutes, adjustable with `--timeout <seconds>`.

`list` includes the current user's Store/MSIX packages together with registry and MSI apps; in the GUI they are shown on a separate **Store apps** tab. Framework, resource, bundle, and system-signed packages are filtered out. Store/MSIX apps have no in-app uninstall command: `unis uninstall` on one reports that it is managed in Windows Settings, and the GUI's **Manage in Settings** action opens Windows Settings at Apps & features.

`scan` scans leftovers by application id or name; if the app is no longer in the installed list, it scans candidate install folders, application data, shortcuts, app software and uninstall registry keys, file associations, COM registrations, services, startup entries, and scheduled tasks by name or registry app id (name matches need review). A typed name must match the full app name or registry identifier, ignoring case — partial and fuzzy matching are not used. The GUI exposes the same flow through **Scan leftovers**, putting **Scan this PC** (`unis scan --global`) first as the primary action while exact-name scanning stays a secondary option; the global scan collects names from allow-listed install and app-data folders and uninstall registry keys that do not belong to an installed app or system container, then looks for matching files, shortcuts, registry entries, services, startup entries, file associations, COM registrations, and scheduled tasks. Every global result is a name match under "needs review" and is not selected by default. The global registry search is bounded rather than exhaustive, so leftovers whose names no longer appear in any of those sources still need an exact name scan. Only safe-to-clean items are selected by default; `--include-review` also selects needs-review items. `--dry-run` only prints the grouped preview; cleanup requires confirmation, and non-interactive calls need `--yes`. Cleanup checks occupancy, then moves selected items into quarantine and prints the backup id. Pass `--no-backup`, or clear the backup option in the GUI cleanup dialog, to permanently delete selected items without creating a backup; this requires explicit confirmation and cannot be undone. Selected items that no longer exist are skipped; if all are gone, no empty backup is created and nothing-to-do is reported. In the GUI, scans show live phase progress and a **Cancel scan** button; cancelling a running scan returns to the dialog without saving partial results, while cancelling a rescan or pre-cleanup refresh restores the previous preview unchanged and never starts cleanup. The last global scan and per-name scans are cached for the current window session, so reopening the same target or last PC scan does not scan again; **Rescan** refreshes cached results, and **Clean selected** always refreshes the scan first, drops items that no longer exist, and keeps your choices for items that remain. Cached results are cleared after cleanup, uninstall, or restore; if nothing is left, an informational notice explains that no backup was created.

`restore <backup id>` validates the backup and all targets first; if a target path already exists, `--overwrite` is required, otherwise nothing is modified and exit code `183` is returned. Repeat `--item <number>` to restore only those 1-based targets shown by the plan; conflicts are then checked only among the selected targets. `--dry-run` only lists targets and conflicts. Exit codes: `0` success, `1602` user cancelled, `183` restore conflict, other errors `1`; uninstall additionally distinguishes `3010`/`1641`/`1602`/`1603` outcomes.

`history` prints the local timeline of uninstall, cleanup, and restore outcomes, newest first; `--json` prints the versioned structure. Confirmed uninstalls, cleanups, and restores are recorded automatically. The GUI **History** page shows the same timeline with a **Restore…** action for cleanup entries whose quarantine backup still exists, rechecks restart-pending uninstalls on the next launch, and lets you choose which targets of a backup to restore. The history file is local to the device and is removed by self-uninstall.

`owner --path <path>` finds which installed apps own a file or folder, and `owner --window <pid>` does the same for an open window listed by `owner --windows` (process id, title, and executable). Results are read-only and rank a registered install location above name matches, showing the evidence for each candidate; when no installed app clearly owns the item, an orphan candidate derived from the folder or window name can be reviewed with `unis scan <name>`. `--json` prints the observation, matches, and orphan candidate. The GUI exposes the same lookup through **Find owner** in the toolbar: a match opens that app's uninstall confirmation, and an orphan candidate opens the exact-name leftover scan.

`--uninstall` removes unis itself: the installed build confirms and then launches the sibling Inno uninstaller, which runs `unis.exe --uninstall --quiet` before deleting program files to clean settings, cache, logs, IPC, and history files; the portable build has no uninstaller, so after confirmation it only removes that owned data and asks you to delete the executable manually. Both keep quarantine backups. Non-interactive calls need `--yes`, declining confirmation returns `1602`, and `--dry-run` only shows the plan; `--quiet` is the silent installer hook and never launches the Inno uninstaller.

## Development

Environment, build, test, and validation levels are in [docs/development.md](docs/development.md). Quick check:

```bash
cargo test -p unis-core
cargo lint
```

## License

[GNU Affero General Public License v3.0 only](LICENSE) (AGPL-3.0-only).
