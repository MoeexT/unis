# unis

An open-source uninstall utility for Windows 10 and Windows 11, aiming to replace Uninstall Tool in everyday use.

> Status: early development. The native GPUI interface provides an installed-app list, uninstall confirmation and execution, leftover preview and cleanup, quarantine backup management, and settings; the CLI supports `list`, `uninstall`, `scan`, `restore`, and `--uninstall` self-uninstall; release scripts produce a portable executable and an Inno Setup installer. Behavior and scope follow `docs/`.

## Current capabilities

- **Installed-app list**: registry (HKLM/HKCU, 64/32-bit views) and MSI, with search, sorting, icons, and details
- **Uninstall**: interactive and silent modes, on-demand elevation, exit codes, and reboot notices
- **Leftover scan**: rule matching plus before/after uninstall snapshots, manual scans for already-uninstalled apps, a global **Scan this PC** scan for orphaned install and app-data folders (with matching registry entries and shortcuts), a comparison summary after a successful uninstall, and preview before cleanup; cleaning refreshes the scan first so leftovers already removed by the uninstaller disappear instead of causing missing-file errors
- **Backup and restore**: move files into quarantine and export registry entries before cleanup by default, then restore them later; an explicit no-backup option permanently deletes selected leftovers
- **CLI**: list, uninstall, scan, and restore, with `--json` and silent modes
- **Interface**: GPUI, pure Rust, no WebView; uninstall shows live stages and the process PID with cancellable waiting; cleanup shows stages and progress, can be cancelled, and accurately reports restored or preserved staging content; keyboard support, Chinese/English, light/dark themes, and persisted language, theme, system-component/update visibility, and list column widths
- **Delivery**: `scripts/build-release.ps1` produces a single-file portable executable, an Inno Setup 6.7.4+ installer (with uninstall entry and self-uninstall), a license, and a SHA-256 manifest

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
unis --uninstall --dry-run
unis --uninstall
unis --uninstall --yes --json
```

`--silent` uses the quiet uninstall command; `--yes` only skips confirmation; `--dry-run` only shows the plan. Both interactive and silent runs distinguish success, reboot required, user cancellation, timeout, and failure. A read-only pre-uninstall snapshot is captured before execution; after success the same plan compares the post-uninstall state and prints a leftover summary (`--json` adds a `leftovers` field), but never cleans automatically, and a failed, cancelled, or timed-out uninstall does not scan. The default uninstaller wait is 30 minutes, adjustable with `--timeout <seconds>`.

`scan` scans leftovers by application id or name; if the app is no longer in the installed list, it also scans candidate install folders, application data, shortcuts, and app software/uninstall registry keys by name or registry app id (name matches need review). A typed name must match the full app name or registry identifier, ignoring case — partial and fuzzy matching are not used. The GUI exposes the same flow through **Scan leftovers**, together with **Scan this PC** (`unis scan --global`), which checks the allow-listed install and app-data folders for leftover folder names that do not belong to an installed app or system container and then looks for matching files, shortcuts, and registry entries. Every global result is a name match under "needs review" and is not selected by default. The global scan does not enumerate every registry key or shortcut on its own, so leftovers whose folders are all gone need an exact name scan. Only safe-to-clean items are selected by default; `--include-review` also selects needs-review items. `--dry-run` only prints the grouped preview; cleanup requires confirmation, and non-interactive calls need `--yes`. Cleanup checks occupancy, then moves selected items into quarantine and prints the backup id. Pass `--no-backup`, or clear the backup option in the GUI cleanup dialog, to permanently delete selected items without creating a backup; this requires explicit confirmation and cannot be undone. Selected items that no longer exist are skipped; if all are gone, no empty backup is created and nothing-to-do is reported. In the GUI, clicking **Clean selected** refreshes the leftover scan first, drops items that no longer exist, and keeps your choices for items that remain; if nothing is left, an informational notice explains that no backup was created.

`restore <backup id>` validates the backup and all targets first; if a target path already exists, `--overwrite` is required, otherwise nothing is modified and exit code `183` is returned. `--dry-run` only lists targets and conflicts. Exit codes: `0` success, `1602` user cancelled, `183` restore conflict, other errors `1`; uninstall additionally distinguishes `3010`/`1641`/`1602`/`1603` outcomes.

`--uninstall` removes unis itself: the installed build confirms and then launches the sibling Inno uninstaller, which runs `unis.exe --uninstall --quiet` before deleting program files to clean settings, cache, logs, and IPC files; the portable build has no uninstaller, so after confirmation it only removes that owned data and asks you to delete the executable manually. Both keep quarantine backups. Non-interactive calls need `--yes`, declining confirmation returns `1602`, and `--dry-run` only shows the plan; `--quiet` is the silent installer hook and never launches the Inno uninstaller.

## Development

Environment, build, test, and validation levels are in [docs/development.md](docs/development.md). Quick check:

```bash
cargo test -p unis-core
cargo lint
```

## License

[GNU Affero General Public License v3.0 only](LICENSE) (AGPL-3.0-only).
