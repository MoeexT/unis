# unis-probe scenarios

`steps/*.json` describes executable interface scenarios. The outer structure matches Argus's `window-probe`: `about`, `window`, `steps`; each step may contain `control`, `wait`, `inspect`, `label`, `expect`, `capture`. The probe binary is not built yet; scenarios currently serve both as headless GPUI test specifications and as a manual visual checklist, and must be kept in sync when changing the interface.

## Current fields

- `window`: logical window size `[width, height]`.
- `fixture`: `inventory` uses fictional in-memory applications (Contoso, Fabrikam, one system component, one update); `inventory-icons` uses the same list with a valid icon for Contoso and a missing icon for Fabrikam to verify the initial fallback; `leftover-preview` uses a fictional leftover report (safe-to-clean install folder of 2 MB and an uninstall registry key, needs-review app-data folder of 4 KB, protected reparse point of 1 KB); `uninstall-flow` uses the same list with an in-memory fake action backend where Contoso uninstalls successfully, returns that leftover report, and cleanup returns a fictional backup; `uninstall-nothing-to-do` also returns the leftover report but fake cleanup reports that selected targets no longer exist, verifying the nothing-to-clean message and that no backup is created; `uninstall-rescan` starts from the same list and leftover report, but the refresh scan triggered by clicking clean drops the install-folder item while keeping the user's selected review item, verifying that confirmation reflects only the remaining targets; `uninstall-cancel` stops the fake uninstall while waiting for the uninstaller exit, verifying cancel-wait and the `wait_cancelled` result; `uninstall-cleanup-cancel` stops fake cleanup while moving items into quarantine, verifying cleanup progress, cancelling state, and the restored cancellation result; `backups` provides two fictional quarantine backups (one conflicting Contoso backup and one Fabrikam backup) plus fake restore/delete results; `settings` uses the `inventory` list with an in-memory fake settings backend to verify the settings dialog, live application, saving, and resetting; `global-scan` uses the `inventory` list with an in-memory fake action backend whose global scan returns two needs-review orphan items with nothing selected, verifying the Scan this PC action shown first above the secondary exact-name section, the review-only preview, the global notice, cached reopen without a new backend scan, and explicit Rescan updating the preview, while headless tests cover the progress and cancellation dialogs. None of the fixtures read the real registry, run real uninstallers, or scan or modify the real system, so real machine data never enters scenarios or screenshots.
- `control`:
  - `query`: replace the search box contents.
  - `showSystemAndUpdates`: toggle "Show system components and updates".
  - `click`: click a control marked with `test_support()`, such as `clear-filters`, `language-toggle`, `theme-toggle`, `open-settings`.
  - `locale`: switch the scenario locale (`zh-CN` or `en`) for component scenarios without a title-bar language button.
  - `theme`: `light` or `dark`.
  - `keys`: send keys in order, such as `enter`, `ctrl-f`.
  - `windowScale`: change the window scale factor, such as `1.25`.
- `inspect`:
  - `inventory`: visible row count, total, hidden count, visible ids, selection, locale, theme, focus, loaded icon ids, and fallback ids.
  - `layout`: search box, list, and details pane bounds, whether they overlap, and whether the sum of visible widths of the five list columns fits the list width (`columnsFit`).
  - `leftover`: app name, counts for the three groups, selected counts (total/safe/review), estimated bytes, whether protected items are selectable or selected, locale, and theme.
  - `uninstall`: uninstall result kind, waiting PID, cancelling state, whether a leftover scan started, locale, and theme.
- `expect`: values checked against `inspect` output; `capture` captures only the unis window and uses fictional data.

## Existing scenarios

- `inventory-browse.json`: load, search, empty result, clear filters, show system components and updates, keyboard focus.
- `inventory-icons.json`: background icon loading, missing-icon fallback, Chinese/English, light/dark themes.
- `inventory-locale-theme.json`: Chinese/English and light/dark switching at 900×560.
- `inventory-scales.json`: minimum layout at 100/125/150/200% scale where all five columns fit the list width and stay at or above their minimum widths.
- `leftover-preview.json`: leftover preview groups, default selection, checking review items, disabled protected items, clear and reset selection, Chinese/English, light/dark themes.
- `uninstall-cleanup.json`: fake backend verifying uninstall mode switching, uninstall confirmation, background execution into the leftover preview, cleanup re-confirmation, navigating to the backup list after completion, and Chinese/English/theme switching.
- `uninstall-progress-cancel.json`: click "Cancel waiting" while waiting for the uninstaller exit, verifying cancelling state, that Esc cannot close the dialog, the result explanation, and that no leftover scan starts.
- `cleanup-progress-cancel.json`: verify cleanup stage and completed counts, cancelling state after clicking "Cancel cleanup", that Esc cannot close the dialog, and the restored cancellation explanation without a success notice.
- `cleanup-rescan.json`: clicking clean refreshes the leftover scan, drops an item that vanished after the preview, keeps the user's choice for a surviving review item, and shows confirmation listing only the remaining items.
- `scan-global.json`: click Scan leftovers and Scan this PC (the primary action above the secondary exact-name section), verifying the localized global preview with only needs-review items, nothing selected by default, and the notice explaining where the results came from; close and reopen the scan dialog to use the cached result without rescanning, then click Rescan and verify the refreshed preview. Scan progress bars and cancel buttons are verified by headless UI tests.
- `cleanup-nothing-to-do.json`: selected leftovers disappear just before backend cleanup; confirming cleanup shows the "No leftovers to clean" notice without error or backup creation.
- `backups-restore.json`: verify the backup status entry, backup list, restore conflicts and explicit overwrite, permanent backup deletion confirmation, and Chinese/English/dark theme.
- `settings.json`: open the settings dialog, switch language, theme, and system-component visibility, reset defaults, close with Done and Esc back to search, and verify 100/125/150/200% scales.
