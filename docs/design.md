# Interface design rules

Initial rules, expanded as the interface evolves. References: Argus's `docs/design/README.md` and Arke's `docs/design.md` (repository links and local clones in [references.md](references.md)).

## Principles

- **Information first**: the list is the star; name, publisher, version, size, and install date scan at a glance. Numbers use tabular digits and sort by display precision.
- **Clear states**: installed, uninstalled, reboot required, scanning, safe to clean, needs review, and protected each have explicit text and color, never color alone.
- **Destructive actions stand out**: uninstall and cleanup use warning colors; confirmation dialogs state the affected scope and whether it is backed up.
- **Safe by default**: cleanup always previews first; backup is checked by default and its "restorable" status is visible; disabling backup exposes a danger warning and changes the action to permanent deletion; there is no default one-click silent-clean button.

## Theme and colors

- All colors, radii, shadows, font sizes, and spacing come from `unis-ui` theme tokens; views and components do not write literal colors or ad-hoc sizes.
- Theme choices are follow-system, light, or dark; follow-system reacts to Windows appearance changes, and an explicit choice is saved and restored next launch. Windows 11 supports Mica and system accent color; Windows 10 uses opaque backgrounds.
- Text contrast against backgrounds is at least 4.5:1, state badges at least 3:1 against adjacent colors; keyboard focus shows a focus ring.
- Accent color is for selection, focus, and primary buttons; destructive actions use a separate danger color, never mixed.

## Layout and components

- Main window: top toolbar (search, filter, scan leftovers, backups, refresh), program list, optional right/bottom details, status bar (count, scan result, backup usage).
- Buttons, inputs, selects, switches, checkboxes, dialogs, tables, and tooltips all come from `unis-ui::components`; pages do not reimplement them.
- Long lists virtualize; columns can be resized and preferences remembered; sortable headers use enums rather than string branching.
- List column widths: when the window is too narrow for preferred widths, each column keeps its minimum width first, then remaining space above the minimum sum is distributed proportionally to preferred extras so nothing is clipped horizontally; widening restores preferred widths. Dragging a column edge in a narrow window saves only that column's delta, not temporary shrinkage of other columns.
- Details pane: version, size, and install date use compact key-value rows; install location, uninstall command, and quiet uninstall command wrap fully in a monospace font with copy buttons on the right that briefly show a done state. Empty values show "Unknown"; MSI programs without an uninstall command explain that Windows Installer manages them and hide the copy button.
- Scrollable areas (details pane, modal body, leftover preview) show themed scrollbars while scrolling to hint at content folded by window height; scrollbars are overlays that do not change content width and are hidden when content fits.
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
- The same dialog offers **Scan this PC** for users who do not know the exact name. It collects names from the allowed install and app-data folders and uninstall registry keys that do not belong to an installed app or a known system container, then feeds those names through the same name-match lookup (files, shortcuts, registry keys and values, file associations, COM registrations, services, startup entries, and scheduled tasks). Every global result is a name match under **Needs review** and none is selected by default; the preview explains why these items were found.
- Successful per-name and **Scan this PC** scans are cached in memory for the current window session; reopening the same target or the cached PC scan shows the cached preview with default selection without scanning again. A **Rescan** action refreshes the current preview and updates the cache, preserving choices for surviving items; cleanup always refreshes through the backend before confirmation, while cleanup completion, any finished uninstall attempt, or a successful restore clears cached results.
- Focus stays inside an open dialog and returns to the triggering control after close.
- Dialog overlays start below the title bar, so the main window can still be dragged while an uninstall, cleanup, or other dialog is open; title-bar language, theme, and settings buttons are disabled while a dialog is active so they cannot replace it.
- The title-bar settings button opens settings; while the settings dialog is open, focus stays inside it, and Esc or "Done" closes it back to the search box.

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
- New interface work adds GPUI tests and step-file scenarios (actions → assertions/screenshots), verifying 100/125/150/200% scale and both languages.
- Capture only unis's own window, never the whole desktop, and never steal foreground focus.
