---
kind: fix
area: core
---

Broken-reference checks now resolve the executable inside `cmd /c` and `start` wrapper commands and expand environment variables before testing the target path. Context-menu and URL-handler commands that point to a valid executable through a wrapper are no longer reported as broken, while paths whose names contain `.exe` in a folder segment are still checked accurately.
