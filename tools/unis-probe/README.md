# unis-probe scenarios

`steps/*.json` describes executable interface scenarios. The outer structure matches Argus's `window-probe`: `about`, `window`, `steps`; each step may contain `control`, `wait`, `inspect`, `label`, `expect`, and `capture`.

The general probe binary is not built yet. Headless GPUI tests are the current executable validation path for interaction state, keyboard focus, layout, themes, languages, and scales. These JSON files remain the shared specification and manual visual checklist, including deterministic `capture` names.

Appearance and motion have an executable baseline renderer in the ignored `unis-ui` test `render_appearance_screenshots`. It opens unis's own GPUI windows, renders them with `Window::render_to_image`, and saves fictional-fixture screenshots using an in-memory settings backend and injected deterministic `SystemAppearance` snapshots. The settings captures exercise the Arke-style layout: miniature window theme previews, circular accent swatches, five miniature base-tone surface previews, compact material and motion chips, and custom color pickers that appear only when a custom choice is active. The committed baselines live in `docs/screenshots/appearance-motion/`.

Regenerate them into a review directory from PowerShell:

```powershell
$env:UNIS_SCREENSHOT_DIR = (Join-Path $PWD 'target\appearance-screens-test')
cargo test -p unis-ui --locked render_appearance_screenshots -- --ignored --nocapture
```

Review the resulting PNG images before replacing committed baselines. They cover the top navigation and Settings page in Chinese and English, 100/125/150/200% scale, custom colors, reset preservation, high contrast, reduced and off motion, the base-tone preview cards, the Windows 10 solid fallback, the UI state reported when the snapshot exposes real Mica support, the installed list, and the System components tab. Because the Windows snapshots are injected, these images verify the settings UI and capability/fallback presentation, not that DWM attached a live Mica backdrop. The ignored machine test `unis_platform::appearance::tests::reads_real_system_appearance` covers real-system signal reads; checking the actual backdrop still requires running unis on supported Windows 11 hardware.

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
  - `settings-appearance` uses the same in-memory settings backend plus a deterministic Windows appearance snapshot so Mica, solid fallback, system accent, animation preference, and high contrast can be switched without reading or changing the real machine.
  - `global-scan` returns two needs-review orphan items, none selected, from a fake global scan.
- `control`:
  - `query`: replace the search box contents.
  - `click`: click a control marked with `test_support()`, such as `nav-software`, `nav-system-components`, `nav-updates`, `nav-settings`, `clear-filters`, `uninstall-confirm`, `task-hide`, `task-strip-view`, `task-outcome-review`, `review-resume`, or `leftover-done`.
  - `locale`: switch between `zh-CN` and `en` for scenarios without a title-bar language button.
  - `theme`: `light` or `dark`.
  - `keys`: send keys in order, such as `enter`, `escape`, or `ctrl-f`.
  - `windowScale`: change the scale factor, such as `1.25`.
  - `scroll`: scroll a marked surface such as `settings-scroll-body` or `modal-scroll-body` by `dy` logical pixels.
  - `appearanceColor`: set the custom base tone and/or accent color through the color pickers using `#RRGGBB`, for example `{"accent":"#FFF800"}`.
  - `systemAppearance`: replace the fictional Windows snapshot with `theme`, `accent`, `transparency`, `animations`, `highContrast`, and `micaCapability` (`available`, `unsupported-version`, `composition-disabled`, or `renderer-unsupported`). This changes only the injected snapshot.
  - `columnWidths`: set the five inventory column widths to check that appearance-only reset preserves them.
- `inspect`:
  - `inventory`: current page (`software`, `system-components`, `updates`, or `settings`), visible row count, total, hidden count, visible ids, selection, locale, theme, focus, loaded icon ids, and fallback ids.
  - `layout`: search, list, and details bounds, overlap, and whether all five visible list columns fit above their minimum widths.
  - `leftover`: focused leftover app name, counts for safe-to-clean/needs-review/protected, selected counts, estimated bytes, selectability, locale, and theme.
  - `review`: whether a parked review strip is available, its app name, selection count, cleanup state, and whether a dialog is covering it.
  - `task`: whether a task is active, its stage (`scan`, `uninstall`, or `cleanup`), parked-strip state, disclosure state, cancelling state, cancel effect, outcome kind, primary outcome action, and covering dialog.
  - `uninstall`: uninstall result kind, waiting PID, cancelling state, whether a leftover scan started, locale, and theme.
  - `appearance`: saved and effective theme, base tone, accent (including whether a custom color was adjusted), material and fallback reason, Mica disabled state and accessible reason, motion and effective motion, high-contrast state, disabled control groups, minimum contrast ratios, and whether danger colors remain independent of accent.
  - `settings`: locale, legacy system-component visibility value, column widths, and saved appearance/motion choices for reset-preservation checks.
- `expect`: values checked against `inspect` output.
- `capture`: names a deterministic unis-window-only screenshot in fictional data. It never captures the desktop or real machine inventory.

## Scenario contracts

- `inventory-browse.json`: load, search, empty result, clear filters, top navigation between Software, System components, and Updates & patches, and keyboard focus. Column headers are marked with tuple ids `("app-sort-header", column)` (driver selectors `id:app-sort-header-<column>`) and toggle immediately between descending and ascending without a third state.
- `inventory-icons.json`: background icon loading, missing-icon fallback, Chinese/English, light/dark.
- `inventory-locale-theme.json`: Chinese/English and light/dark at 900×560.
- `inventory-scales.json`: 100/125/150/200% scale with five columns fitting their minimum layout.
- `leftover-preview.json`: classification groups, selection rules, protected items, reset/clear, both languages, light/dark.
- `interaction-foundation.json`: task dock, hide into strip, restore, hide before completion, workspace outcome, review from the outcome, park in the review strip, and resume the same review with its selection.
- `uninstall-cleanup.json`: mode choice, uninstall confirmation, leftover preview, explicit cleanup confirmation, workspace outcome with **View backups**, and the backup list in both languages and themes.
- `uninstall-progress-cancel.json`: hide and restore a waiting uninstall, request cancel-wait, verify the disabled cancelling state, accurate keep-running explanation, and that no scan starts.
- `cleanup-progress-cancel.json`: hide and restore cleanup, request cancellation, verify accurate rollback outcome, then open **Review leftovers** and see the retained selection and cancellation state.
- `cleanup-rescan.json`: clean starts a visible refresh task in the workspace, drops a vanished item, preserves surviving selections, and then shows confirmation for remaining targets.
- `scan-global.json`: the Cleanup page's **Scan leftovers** card with **Scan this PC** above the secondary exact-name section, review-only global results, park/resume/discard in the review strip, cached **View last results**, and explicit **Rescan**.
- `cleanup-nothing-to-do.json`: selected targets vanish before cleanup; a calm workspace outcome reports no work and no backup.
- `backups-restore.json`: backup status, list, restore conflicts and explicit overwrite, permanent backup deletion confirmation, and language/theme coverage.
- `settings.json`: top navigation, the persistent Settings page, language, theme, reset all, Esc keeping Settings open, keyboard page shortcuts, and all supported scales.
- `appearance-motion.json`: theme preview cards, base-tone preview cards and custom base picker, system/preset/custom accent swatches and custom accent picker, real Mica versus Windows 10 solid fallback, high-contrast override, system/full/reduced/off motion, appearance-only reset preserving other preferences, reset-all, both languages, and 100/125/150/200% scale capture names.

None of the fixtures read the real registry, run real uninstallers, or modify real files, registry keys, or backups. Real machine data, user directories, and desktop screenshots must never be committed.
