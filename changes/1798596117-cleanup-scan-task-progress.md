---
kind: fix
area: ui
---

Broken-reference sweeps and shared-runtime analysis now report live progress in the bottom task dock and can be cancelled instead of running silently. Broken references show the current phase with an indeterminate bar plus checked and found counts, shared runtimes show analyzed apps out of the total, files scanned, and the current app in details, and cancelling either keeps the previous results and offers retry from the outcome.
