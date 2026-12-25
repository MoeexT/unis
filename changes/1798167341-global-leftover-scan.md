---
kind: feature
area: leftover
---

You can now scan this PC for folders and uninstall registry entries left behind by software that is no longer installed, plus matching files, shortcuts, registry entries, services, startup entries, file associations, COM registrations, and scheduled tasks, from the Scan leftovers dialog or with `unis scan --global`; every result needs review and none is selected by default, and long result lists scroll inside the preview. The GUI caches the last global scan and per-name scans for the current window session so reopening the same target or last PC scan is instant; **Rescan** refreshes the results, and cleanup always rescans first and clears cached results after changes. Typed scans now state that they match the full app name or registry identifier exactly, ignoring case, rather than partially or fuzzily.
