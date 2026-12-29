---
kind: feature
area: leftover
---

Cleanup scans now miss fewer items and raise fewer false alarms: **Scan this PC** also searches names from up to 16 recently successful uninstalls without auto-selecting anything, broken-reference checks ignore PATH entries that still contain an unresolved `%NAME%` variable or are wrapped in quotes, and shared-runtime analysis descends into app subfolders and recognizes common VC++, .NET, and Java display names. Every cleanup candidate still requires confirmation, and shared-runtime findings remain advisory.
