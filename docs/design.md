# Interface design rules

Initial rules, expanded as the interface evolves. References: Argus's `docs/design/README.md` and Arke's `docs/design.md` (repository links and local clones in [references.md](references.md)).

## Principles

- **Information first**: the list is the star; name, publisher, version, size, and install date scan at a glance. Numbers use tabular digits and sort by display precision.
- **Clear states**: installed, uninstalled, reboot required, scanning, safe to clean, needs review, and protected each have explicit text and color, never color alone.
- **Destructive actions stand out**: uninstall and cleanup use warning colors; confirmation dialogs state the affected scope and whether it is backed up.
- **Safe by default**: cleanup always previews first; backup is checked by default and its "restorable" status is visible; disabling backup exposes a danger warning and changes the action to permanent deletion; there is no default one-click silent-clean button.
- **Persistent workspace, decisions on demand**: the main window is the durable place to browse and watch work. Dialogs pause only for decisions that need an immediate answer; scans, waits, and cleanup never depend on a progress dialog staying open. Leaving a progress view never cancels the task or removes the way back to it.
- **Progressive disclosure**: the default view presents the decision and outcome in plain language. Full commands, rules, paths, and raw errors are available on demand. Do not create separate basic and advanced modes, and do not add a setting when a sensible default and an optional detail solve the problem.

## Interaction model

### One workspace, three supporting surfaces

- The workspace is persistent: title bar, toolbar, installed-app list, details, optional task and review surfaces, and status bar stay in place. A task never replaces the list with a full-window progress page.
- A running task appears in the **task dock** above the status bar. The dock shows the task title, current phase, known counts or real activity, the effect of cancelling, a **Hide** control, optional details, and the task's cancel command. Hiding collapses the dock to a persistent **task strip** with a one-line summary and **View task**. The task keeps running while hidden.
- `Esc` hides the expanded task view when no dialog is open. It is a view command, not cancellation. Starting a chained phase, such as the post-uninstall leftover scan, preserves whether the task view was expanded or collapsed.
- A finished task becomes one **task outcome** in the same workspace surface. The outcome states what happened, what changed or remained untouched, and exactly one primary continuation when one exists: retry the scan, review leftovers, continue to cleanup, or view backups. **Dismiss** is secondary when a continuation is primary and is the only action otherwise. An outcome stays until the user acts or dismisses it.
- A finished scan may surface its focused leftover preview when the user is still in that task view. The preview is backed by persistent review state, not by the dialog itself. Closing the preview stores it behind a **review strip** with **Resume** and **Discard**. Resuming reopens the same review entity, including item choices and scroll position.
- The task and review surfaces never compete for the same context. The review strip is visible only when no dialog and no task bar are using the workspace. A task outcome carries the primary **Review leftovers** or **Continue to cleanup** action while a review is parked. Cleanup success invalidates the review instead of leaving a stale way to revisit cleaned targets.
- Dialogs are for an immediate decision or focused review: choosing a scan target, confirming uninstall, confirming cleanup, reviewing leftovers, resolving a restore conflict, deleting a backup, or changing settings. A dialog may be closed or backed out where the action is not already committed. Backup restore and delete execution still use the older blocking busy dialog and are the main existing flow not yet migrated to the task dock.

### State ownership and recovery

- `TaskBoard` owns task and outcome presentation state; `Modal` and `LeftoverPreviewView` own only what is currently in front of the user. The app layer and `AppActions` port perform scans, uninstalls, cleanup, backups, and restore off the UI thread. The UI sends commands, receives progress and completion events, updates the task model, and renders it; `render` performs no I/O or waiting.
- Task stages carry phase and useful quantities such as completed locations, entries examined, candidates found, the uninstaller PID, selected target count, cleanup phase, and completed targets. A determinate progress bar is used only when the total is known. Open-ended discovery uses counts and current activity rather than an invented percentage.
- The cancel command is unavailable while cancellation is being accepted and changes to **Cancelling…** without replacing the last real stage. The consequence is derived from the current task stage and cleanup mode, shown next to the command, and phrased in terms of what has already happened and what can still change.
- Task details are collapsed by default and retain their disclosure state across hide and return. Selection, locale, and scroll position live in the review entity or an entity-owned scroll handle, so refresh, cancel, hide, and resume do not silently reset them.
- Starting a task moves focus to the task surface. Hiding a task or dismissing an outcome returns focus to search; opening a task from the strip focuses the task surface again. A modal traps focus while open and closing it returns focus to search, where the review strip or task strip remains reachable. A parked review that can be resumed is not discarded by `Esc` or by leaving the task view.

### Cancellation contract

| Task | What requesting cancellation does | What remains afterwards |
| --- | --- | --- |
| Read-only scan | Stops at the reached phase. A partial scan is never saved as a result. | Previous results and cache entries remain usable; the outcome offers retry where the target is known, and cleanup cannot use partial data. |
| Uninstall wait | Before launch, prevents the uninstaller from starting. After it has started, only stops unis from waiting and never terminates the uninstaller. | The result explains that the uninstaller may still be running, makes no rollback claim, and does not start a post-uninstall scan. |
| Cleanup with backup | Stops after the current item. Items already completed remain in a published backup, or are restored or reported as staging when rollback is incomplete. | The review remains reachable with the precise completion and rollback state; the user decides whether to review again. |
| Permanent cleanup | Stops after the current item and cannot restore what was already deleted. | The outcome states the completed count and irreversibility; remaining selected items stay in the review for a new decision. |

### Controls and state language

- `unis-ui::components` is intentionally small. `ActionTone` defines the action hierarchy: primary for the one next step, secondary for cancel/back, quiet for low-emphasis view commands, warning for reversible destructive work such as backup-and-clean, and danger for irreversible deletion. The same tone never carries different meanings in two places.
- Inputs, checkboxes, radios, tables, focus traps, and base button keyboard behavior come from `gpui-kit`. Shared wrappers add unis hierarchy and semantics rather than rebuilding interaction primitives. Disabled controls stay visibly disabled, preserve their readable name, and explain blocking context where needed.
- `NoticeTone` and `notice_panel` carry info, success, warning, and error meaning with both icon and text. `state_view` is the common presentation for empty, loading, error, and permission-denied states; the owning view supplies a concrete next step such as retry or clear filters. Errors that can be corrected keep the previous usable view and put recovery beside the failed decision instead of replacing the workspace.
- `disclosure_toggle`, `progress_meter`, and `fact_line` cover the progressive-detail, progress, and technical-fact patterns used by tasks. Do not grow a general component library for controls no current flow uses.

### Themes, scale, language, and motion

- Every surface uses semantic theme tokens and must remain legible in light and dark themes at 100%, 125%, 150%, and 200% Windows scale. At the minimum 900×560 window, task headers, cancel controls, outcome actions, and review-strip actions stay inside the window; long outcome bodies scroll within the task surface so the primary action remains reachable.
- English and Simplified Chinese copy have the same state and action meaning. Layouts truncate long app names without hiding the task or review actions, and wrap long outcome copy inside its scroll region.
- Focus, hover, pressed, disabled, and destructive states are conveyed by structure or text as well as color. Task and dialog controls have accessible names; cancellation consequences remain attached to the cancel control as explanatory text and tooltip.
- Motion follows the existing short easing and reduced-motion rule. A static change of state never depends on an animation to be understood.

### Current proof and follow-up

The installed-app flow proves the model end to end: find an app, confirm uninstall, watch or hide the task, cancel only what the current stage permits, finish or continue from an outcome, refresh and review leftovers, confirm cleanup, and enter backups from the result. Settings, backup browsing, and restore/delete confirmations remain immediate decision dialogs. Restore and backup deletion still block in a busy dialog after confirmation and should move to task outcomes when those flows are next revised. A dedicated permission-denied recovery page is represented by the shared state view and copy pattern, but no current flow has enough structured permission evidence to route to it automatically.

## Theme and colors

- All colors, radii, shadows, font sizes, and spacing come from `unis-ui` theme tokens; views and components do not write literal colors or ad-hoc sizes.
- Theme choices are follow-system, light, or dark; follow-system reacts to Windows appearance changes, and an explicit choice is saved and restored next launch. Windows 11 supports Mica and system accent color; Windows 10 uses opaque backgrounds.
- Text contrast against backgrounds is at least 4.5:1, state badges at least 3:1 against adjacent colors; keyboard focus shows a focus ring.
- Accent color is for selection, focus, and primary buttons; destructive actions use a separate danger color, never mixed.

## Layout and components

- Main window: top toolbar (search, filter, scan leftovers, backups, refresh), program list, optional right/bottom details, status bar (count, scan result, backup usage).
- Buttons, inputs, selects, switches, checkboxes, dialogs, tables, and tooltips use the shared `gpui-kit` primitives; pages do not reimplement them. `unis-ui::components` adds only unis-specific hierarchy and state wrappers used by current flows.
- Long lists virtualize; the leftover review builds only the rows in view, caches selection totals, and keeps its virtual scroll position when the review is parked and resumed; columns can be resized and preferences remembered; sortable headers use enums rather than string branching.
- List column widths: when the window is too narrow for preferred widths, each column keeps its minimum width first, then remaining space above the minimum sum is distributed proportionally to preferred extras so nothing is clipped horizontally; widening restores preferred widths. Dragging a column divider is a live two-column splitter: while the pointer is down, both adjacent columns update together so the boundary follows it, the left column trades width with its right neighbor while other columns stay in place, and the drag stops when either adjacent column reaches its minimum or maximum width instead of growing into unused window space. A narrow-window resize preserves the relative width preferences without reshuffling unrelated displayed columns. Installed-list headers and cells stay left-aligned so resizing keeps content anchored at the left edge and reveals or removes space next to the divider.
- Details pane: version, size, and install date use compact key-value rows; install location, uninstall command, and quiet uninstall command wrap fully in a monospace font with copy buttons on the right that briefly show a done state. Empty values show "Unknown"; MSI programs without an uninstall command explain that Windows Installer manages them and hide the copy button.
- Scrollable areas (details pane, modal body, leftover preview, task details, and task outcomes) show themed scrollbars while scrolling to hint at content folded by window height; scrollbars are overlays that do not change content width and are hidden when content fits.
- Empty, loading, no-results, permission-denied, and uninstall-failed states each have dedicated screens and next actions.
- The settings dialog centrally manages interface language, theme, system-component/update visibility, column reset, and reset-all; changes apply immediately and save in the background; read/write failures show a dismissible error without blocking use.

## Interaction and keyboard

- Every flow is keyboard-completable: Up/Down selection, Enter opens details, Ctrl+F search, Delete uninstall (confirmation configurable), Esc closes dialogs.
- The search box auto-focuses; IME input works and composition does not trigger shortcuts.
- Uninstall and cleanup progress can be cancelled; after cancellation, state what step was reached and never pretend changes were rolled back.
- Before cleaning, the leftover preview refreshes its scan with the same source (the post-uninstall comparison, the manual name lookup, or the global scan), keeps the user's checkbox choices for items that still exist, and drops vanished items from the preview. The cleanup confirmation then reflects only what remains; when nothing is left, show a calm informational notice instead of an error, and when only protected items remain, return to the refreshed preview. A refresh failure keeps the previous preview with a retryable warning and never starts cleanup.
- Targets that disappear in the final moment after confirmation are still skipped; when all targets are gone, report nothing to clean without creating an empty backup or error.
- The cleanup confirmation keeps **Back up selected items before cleaning** checked by default. Clearing it changes the explanation and confirm button to an irreversible permanent-delete action; progress and cancellation copy must state that deleted items cannot be restored.
- **Scan leftovers** asks for an app name or registry identifier, supports submitting with Enter, and explains that name-derived candidates always need review. The dialog states that typed input is an exact, case-insensitive match on the full app name or registry identifier; partial and fuzzy matching are not used.
- The same dialog offers **Scan this PC** for users who do not know the exact name. It collects names from the allowed install and app-data folders and uninstall registry keys that do not belong to an installed app or a known system container, then feeds those names through the same name-match lookup (files, shortcuts, registry keys and values, file associations, COM registrations, services, startup entries, and scheduled tasks). Registry matches use the full discovered names and their compact forms rather than broad vendor tokens or every planned path, so the review stays specific instead of filling with unrelated registrations. Every global result is a name match under **Needs review** and none is selected by default; the preview explains why these items were found.
- Successful per-name and **Scan this PC** scans are cached in memory for the current window session. Closing the preview parks it in the review strip; reopening the same target or choosing the cached PC scan resumes that review without scanning again and preserves its choices and scroll position. Reviews with thousands of entries render only the rows in view, so reopening cached results from **View last results** is immediate and keeps the scroll position. A **Rescan** action refreshes the same review and updates the cache, preserving explicit selected and cleared choices for surviving items; cleanup always refreshes through the backend before confirmation, while cleanup completion, any finished uninstall attempt, or a successful restore clears cached results.
- Focus stays inside an open dialog. Closing a decision or preview returns focus to search; resuming a parked review or opening a task moves focus to that surface.
- Dialog overlays start below the title bar, so the main window can still be dragged while an uninstall, cleanup, or other dialog is open; title-bar language, theme, and settings buttons are disabled while a dialog is active so they cannot replace it.
- The title-bar settings button opens settings; while the settings dialog is open, focus stays inside it, and Esc or "Done" closes it back to the search box.

### Progress and cancellation

- A scan names its current phase and shows useful facts as they become available, such as the location being checked, locations completed, entries examined, or candidates found. Use a determinate bar only where the total is known. When directory discovery is open-ended, show counts and activity rather than inventing a percentage or time remaining.
- Progress does not turn a scan into an unexplained wait: show why it is taking time, keep unrelated parts of the list usable, and keep the current phase visible while cancellation is being accepted.
- Read-only scans can always be cancelled. Cancellation reports the phase reached, keeps the previous results instead of replacing them with partial data, and never enables cleanup from an incomplete scan.

## Motion

- Page switches, dialogs, progress, and list updates use short (about 120–200 ms) easing; no continuous looping animations.
- Respect Windows "reduce motion"; when disabled, switch instantly.
- Changes involving continuous drawing must measure overhead and not slow list scrolling.

## Copy

- Simplified Chinese interface copy uses written-style short sentences, one fact per sentence; buttons use verbs such as "Uninstall", "Scan leftovers", "Restore".
- Error copy explains what happened, the impact, and the next step; raw Win32 codes are not exposed directly but can be expanded in details.
- All interface text lives in `locales/` (zh-CN and en); no hard-coded strings in code.

## Accessibility and testing

- Controls have readable names, roles, and states; icon buttons have text tooltips.
- Accessibility and interaction quality are part of completing a feature, not a later polish pass: keyboard and screen-reader paths, focus restoration, stable selection and scroll position during updates, scaling, reduced motion, and both interface languages must be covered.
- New interface work adds GPUI tests and step-file scenarios (actions → assertions/screenshots), verifying 100/125/150/200% scale and both languages.
- Capture only unis's own window, never the whole desktop, and never steal foreground focus.
