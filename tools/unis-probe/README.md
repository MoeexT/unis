# unis-probe scenarios

`steps/*.json` describes executable interface scenarios. The outer structure matches Argus's `window-probe`: `about`, `window`, `steps`; each step may contain `control`, `wait`, `inspect`, `label`, `expect`, and `capture`.

The probe binary is not built yet. Headless GPUI tests are the current executable validation path for interaction state, keyboard focus, layout, themes, languages, and scales. These JSON files remain the shared specification and manual visual checklist, including deterministic `capture` names for future screenshot baselines. Do not claim that a capture was generated until the probe can render the fictional fixtures and save the image.

## Current fields

- `window`: logical window size `[width, height]`.
- `fixture`: all fixtures use fictional in-memory data and never read the real registry or scan, uninstall, restore, or delete real system data.
  - `inventory` uses Contoso, Fabrikam, one system component, and one update.
  - `inventory-icons` adds one valid icon and one missing icon.
  - `leftover-preview` uses a safe install folder and uninstall key, a needs-review app-data folder, and a protected reparse point.
  - `uninstall-flow` runs a fake successful uninstall for Contoso, returns the leftover report, and returns a fictional backup after cleanup.
  - `uninstall-nothing-to-do` makes selected targets disappear before cleanup and returns a nothing-to-do outcome without a backup.
  - `uninstall-rescan` drops a vanished install folder during the pre-cleanup refresh while retaining the user's selected review item.
  - `uninstall-cancel` keeps the fake uninstaller waiting until unis cancels the wait and returns `wait_cancelled`.
  - `uninstall-cleanup-cancel` cancels fake cleanup while items are being moved into quarantine and returns rollback details.
  - `backups` provides one conflicting Contoso backup, one Fabrikam backup, and fake restore/delete results.
  - `settings` uses an in-memory settings backend.
  - `global-scan` returns two needs-review orphan items, none selected, from a fake global scan.
- `control`:
  - `query`: replace the search box contents.
  - `showSystemAndUpdates`: toggle "Show system components and updates".
  - `click`: click a control marked with `test_support()`, such as `clear-filters`, `uninstall-confirm`, `task-hide`, `task-strip-view`, `task-outcome-review`, `review-resume`, `leftover-done`, or `open-settings`.
  - `locale`: switch between `zh-CN` and `en` for scenarios without a title-bar language button.
  - `theme`: `light` or `dark`.
  - `keys`: send keys in order, such as `enter`, `escape`, or `ctrl-f`.
  - `windowScale`: change the scale factor, such as `1.25`.
- `inspect`:
  - `inventory`: visible row count, total, hidden count, visible ids, selection, locale, theme, focus, loaded icon ids, and fallback ids.
  - `layout`: search, list, and details bounds, overlap, and whether all five visible list columns fit above their minimum widths.
  - `leftover`: focused leftover app name, counts for safe-to-clean/needs-review/protected, selected counts, estimated bytes, selectability, locale, and theme.
  - `review`: whether a parked review strip is available, its app name, selection count, cleanup state, and whether a dialog is covering it.
  - `task`: whether a task is active, its stage (`scan`, `uninstall`, or `cleanup`), parked-strip state, disclosure state, cancelling state, cancel effect, outcome kind, primary outcome action, and covering dialog.
  - `uninstall`: uninstall result kind, waiting PID, cancelling state, whether a leftover scan started, locale, and theme.
- `expect`: values checked against `inspect` output.
- `capture`: names a deterministic unis-window-only screenshot in fictional data. It never captures the desktop or real machine inventory.

## Scenario contracts

- `inventory-browse.json`: load, search, empty result, clear filters, system components/updates, and keyboard focus.
- `inventory-icons.json`: background icon loading, missing-icon fallback, Chinese/English, light/dark.
- `inventory-locale-theme.json`: Chinese/English and light/dark at 900×560.
- `inventory-scales.json`: 100/125/150/200% scale with five columns fitting their minimum layout.
- `leftover-preview.json`: classification groups, selection rules, protected items, reset/clear, both languages, light/dark.
- `interaction-foundation.json`: task dock, hide into strip, restore, hide before completion, workspace outcome, review from the outcome, park in the review strip, and resume the same review with its selection.
- `uninstall-cleanup.json`: mode choice, uninstall confirmation, leftover preview, explicit cleanup confirmation, workspace outcome with **View backups**, and the backup list in both languages and themes.
- `uninstall-progress-cancel.json`: hide and restore a waiting uninstall, request cancel-wait, verify the disabled cancelling state, accurate keep-running explanation, and that no scan starts.
- `cleanup-progress-cancel.json`: hide and restore cleanup, request cancellation, verify accurate rollback outcome, then open **Review leftovers** and see the retained selection and cancellation state.
- `cleanup-rescan.json`: clean starts a visible refresh task in the workspace, drops a vanished item, preserves surviving selections, and then shows confirmation for remaining targets.
- `scan-global.json`: **Scan this PC** above the secondary exact-name section, review-only global results, park/resume/discard in the review strip, cached **View last results**, and explicit **Rescan**.
- `cleanup-nothing-to-do.json`: selected targets vanish before cleanup; a calm workspace outcome reports no work and no backup.
- `backups-restore.json`: backup status, list, restore conflicts and explicit overwrite, permanent backup deletion confirmation, and language/theme coverage.
- `settings.json`: language, theme, system visibility, column reset/reset all, Done/Esc focus return, and all supported scales.

None of the fixtures read the real registry, run real uninstallers, or modify real files, registry keys, or backups. Real machine data, user directories, and desktop screenshots must never be committed.
