---
kind: feature
area: inventory
---

unis now lists the current user's Microsoft Store and MSIX apps on their own **Store apps** tab next to **Software**, which lists desktop apps only; frameworks, resource packages, bundles, and system-signed packages are filtered out. By default **Manage in Settings** and `unis uninstall` open Windows Settings, where these apps are managed; enabling **Allow in-app Store/MSIX removal** in Settings → Safety adds a separate confirmed **Remove package…** action that removes the exact package for the current user, verifies the result by re-checking installed packages, and records the outcome in History (the CLI equivalent is `unis uninstall <app> --allow-high-risk`).
