# Not doing / not yet doing

This page lists requests that were evaluated and are either out of scope or not yet planned for unis, with reasons. It takes precedence over [scope.md](scope.md) when they conflict; open an Issue to discuss new scenarios or data.

## Out of project scope

| Request | Reason | Alternative |
| --- | --- | --- |
| Service, driver, and startup management pages | Argus already implements them fully; unis only covers uninstall-related capabilities | Use Argus; leftover scanning only identifies and cleans entries belonging to the uninstalled software and does not provide a standalone manager |
| Resident administrator service | Large attack surface; v1 only needs per-operation elevation | Start a one-shot elevated helper via `runas` for each operation |
| Enterprise batch uninstall, multi-user auditing, remote management | Personal-tool positioning; no server or account system | Script the CLI |
| Linux / macOS support | Depends on Windows-specific APIs | None |
| HTTP / RPC service | Resident listeners add authentication and maintenance costs | CLI or an on-demand process |
| Bypassing Windows kernel protections or deleting structural OS roots | Can destroy Windows immediately and triggers security software | Hard structural roots (`C:\`, `%SystemRoot%`, `System32`/`SysWOW64`, `Program Files` root, user-profile roots) and junction/symlink targets remain unconditionally blocked; planned M8 high-risk opt-in allows informed users to remove system components, non-allow-listed custom paths, or locking processes only after prominent danger warnings and explicit confirmation |
| Telemetry, ads, accounts | Conflicts with the personal, open-source positioning | None |

## Not in v1

| Request | Reason | Alternative |
| --- | --- | --- |
| Install Tracker | Requires USN Journal / ETW / a resident monitor and is complex | v1 uses rules plus before/after uninstall snapshots; re-evaluate after 1.0 |
| Automatic System Restore points | Time-consuming with uncontrollable permissions and behavior | Quarantine backup and restore |
| Plugin system | High maintenance cost for a single maintainer and a compatibility/security burden | Re-evaluate read-only integrations or an external CLI later; an opt-in on-demand read-only stdio MCP command (`unis mcp`) is planned for M11 |
| Unconfirmed automatic batch cleanup | High risk of accidental deletion | Preview is mandatory; scripts opt in explicitly with `--yes` |

## By design

| Request | Reason |
| --- | --- |
| Elevating at process start or staying elevated as administrator | Too much privilege surface; drag-and-drop, COM, and single-instance behavior all suffer |
| Hard-coding special cases for individual software | Not maintainable; use general rules and user-editable rule files |
| Deleting leftovers without a backup unless the user explicitly opts in | Data safety comes first, so backup stays the default and the irreversible no-backup mode requires a separate warning and confirmation |
| Following junctions/symlinks when deleting targets | Deleting a link's target can destroy unrelated directories |
| Using OpenSpec or a separate PRD | Use `docs/` + `changes/` + executable scenarios to avoid multiple sources of truth; see [development.md](development.md) |
