---
kind: fix
area: backup
---

Cleaning leftovers under protected machine locations such as `ProgramData`, `Program Files`, or `HKLM` (both backed-up and permanent deletion) now elevates through the one-shot administrator helper instead of failing with a misleading backup I/O error, and cancelling UAC cleanly cancels cleanup.
