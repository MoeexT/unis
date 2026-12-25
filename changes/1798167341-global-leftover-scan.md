---
kind: feature
area: leftover
---

You can now scan this PC for folders and uninstall registry entries left behind by software that is no longer installed, plus matching files, shortcuts, registry entries, services, startup entries, file associations, COM registrations, and scheduled tasks, from the Scan leftovers dialog or with `unis scan --global`; every global result needs review and none is selected by default. Running scans stay in the main task workspace with their current phase, known counts, and cancellation effect, and hiding the task keeps it running. Cancelling a scan saves no partial result: the previous review, selection, and cache stay usable, cleanup never starts from incomplete data, and **Rescan** refreshes the parked review. The GUI keeps the last global scan and per-name scans for the current window session, resumes the same review with its selection and scroll position, and states that typed names match the full app name or registry identifier exactly, ignoring case.
