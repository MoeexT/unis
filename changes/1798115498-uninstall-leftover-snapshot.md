---
kind: feature
area: leftover
---

卸载前会自动记录只读快照，卸载成功后与卸载后状态对比；图形界面的残留预览会显示快照对比摘要，`unis uninstall` 也会在结束时列出残留（含 `--json` 输出），但不会自动清理。
