---
kind: fix
area: ui
---

The Delete shortcut now applies only to installed-app lists, so pressing it on Settings, History, or Cleanup no longer opens an uninstall dialog for a hidden selection. Ctrl+F focuses the visible search field of the active page (the app search, the Settings filter, or the Cleanup exact-name field), closing a dialog or a focused field returns focus to that search field or the page root instead of the hidden app search, Ctrl+F is ignored while a dialog is open, and a completed broken-reference cleanup hands focus to its outcome bar.
