---
kind: feature
area: ui
---

The **Cleanup** page now uses a fixed left tool rail for **Scan leftovers**, **Broken references**, and **Shared runtimes** beside one right-hand workspace, so the page itself never scrolls and only the active result list moves. **Scan this PC** is the primary action with exact-name scanning as a secondary option, and results appear in a consistent bounded, virtualized container with a fixed header, compact flat rows, per-item and batch cleanup, a stale-result notice when scan options change, copy-path and open-registry actions on broken-reference rows, and a **Show in list** jump for shared runtimes. Cleanup always asks for confirmation, keeps backup enabled by default, offers an explicit irreversible permanent-delete choice, and reports removed and skipped counts; the page opens from the top navigation or `Ctrl+6` (`Ctrl+7` opens Settings).
