---
type: feat
scope: core
summary_en: Add M12 cleanup intelligence: 404 broken-reference sweeper, in-place cache slimming & config reset, user-registered portable app directories with container-root protection, and static shared-runtime advisor
summary_zh: 新增 M12 智能清理能力：404 失效引用清扫器、就地缓存瘦身与配置重置、带容器根目录保护的便携软件目录管理与静态共享运行库依赖分析顾问
---

- Added `unis_core::broken_refs` and `unis_platform::broken_refs` scanning dead HKCU `PATH` entries, Shell context-menu verbs, custom URL protocol handlers, and opt-in Windows Firewall rules with strict fixed-local-volume (`DRIVE_FIXED`) classification (explicitly flagging removable/offline/network drives to prevent false positives) and JSON quarantine backup/restore.
- Added `unis_core::slimming` and `unis_app::plan_app_slimming` enabling in-place cache/log slimming and opt-in configuration reset without uninstalling while strictly protecting `UserDataOrSaves` and keeping quarantine backup enabled by default.
- Added `unis_core::portable` and `unis_platform::portable` discovering top-level portable tools inside user-registered directories (`settings.portable_roots`) while unconditionally protecting registered container roots from being targeted as a single app.
- Added `unis_core::runtime_advisor` and `unis_platform::runtime_advisor` featuring a pure-Rust PE32/PE32+ import-table (`IMAGE_DIRECTORY_ENTRY_IMPORT`) parser and `.runtimeconfig.json` analyzer that maps apps to shared VC++ / .NET / Java runtimes, explicitly marks unreferenced runtimes as "no static reference found among scanned apps", and never auto-selects them.
- Added M12 settings toggles, on-demand audit actions, portable-root management, details **Slim cache…** action, and CLI commands (`unis sweep`, `unis slim`, `unis portable`, `unis runtimes`).
