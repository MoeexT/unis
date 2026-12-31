---
kind: feature
area: ui
---

Cleanup scan results are organized into collapsible groups: leftover items by classification, app, and file or registry kind, broken references by kind, and shared runtimes by reference status. Clicking a group header smoothly collapses or expands its rows, including reversing mid-transition, while section and app headers stay pinned to the top of the result list and are pushed away by the next group. The skipped-reference panel uses the same animated disclosure and starts collapsed. The embedded leftover workspace starts with every app group collapsed so only the app list is shown at first, uses compact single-line app and kind headers and a slimmer fixed header area, and drops a decision section's header when no parallel section exists while keeping a global **Select all** checkbox in the selection bar.
