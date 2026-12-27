---
type: feat
scope: platform
summary_en: Add bounded redacted local logging, panic/SEH crash capture, release PDB symbols, in-app diagnostic report composer, WARP graphics startup fallback, startup self-healing, isolated icon worker, and versioned schema migrations
summary_zh: 新增本地有界脱敏轮转日志、Panic/SEH 崩溃捕获、发布 PDB 符号包、应用内脱敏诊断报告生成器、WARP 软件渲染自动回退、启动残留自愈、独立图标提取子进程与显式数据版本迁移
---

- Added `unis_core::scrub` and `unis_platform::logging` implementing bounded 512 KiB × 3 rotated redacted local logs in `%LOCALAPPDATA%\unis\logs\` with clean handle closure before self-uninstall.
- Added `unis_platform::crash` installing Rust panic and Windows SEH unhandled-exception hooks that flush queued logs and write scrubbed records to `crash.log`, plus line-table PDB symbol generation (`debug = "line-tables-only"`, `strip = "none"`) archived by `scripts/build-release.ps1`.
- Added the in-app **Report a problem** scrubbed diagnostic composer in `Settings → Updates & diagnostics` with full inspectable preview, copy, save, and prefilled GitHub Issue URL.
- Added `GraphicsStartupGuard` one-shot graphics-startup crash marker triggering automatic WARP software rendering fallback, startup self-healing for stale `.staging-*` and IPC artifacts, and an isolated `--icon-worker` process entry point.
- Added explicit, idempotent schema migrations (`migrate_settings_json`, `migrate_history_json`, `migrate_backup_manifest_json`) wired into settings and history loads.
