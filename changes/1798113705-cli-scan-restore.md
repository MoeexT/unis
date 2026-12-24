---
kind: feature
area: cli
---

`unis scan` 可按应用名称或 ID 扫描残留，默认只选中“可安全清理”项，支持 `--include-review`、`--dry-run`、`--yes` 与 `--json`，清理前检测占用并备份到隔离区。`unis restore <备份 ID>` 可还原备份，目标已存在时需显式 `--overwrite`，并支持 `--dry-run` 与 `--json`。
