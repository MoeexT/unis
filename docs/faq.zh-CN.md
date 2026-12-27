# 常见问题解答（FAQ）

## 为什么采用 AGPL-3.0-only 开源协议？

unis 是面向个人与社区的开源工具，采用 `AGPL-3.0-only` 可确保任何二次修改与衍生版本保持公开透明，与同类开源 Windows 工具（Argus / Arke）保持一致。

## 为什么 Windows SmartScreen 会弹出未知发布者提示？

新发布或尚未积累足够下载信誉的开源程序通常会触发 SmartScreen 提醒。请务必仅从 `https://github.com/MoeexT/unis/releases` 下载，并通过 `SHA256SUMS.txt` 或 `gh attestation verify` 校验文件完整性；完成 SignPath Foundation 开源签名接入后也可直接核验 Authenticode 数字签名。详见 [SECURITY.md](../SECURITY.md)。

## unis 会常驻后台、安装驱动或默认索取管理员权限吗？

**不会。** unis 启动时始终以普通用户权限运行，不安装任何系统服务或内核驱动，仅在执行机器级卸载器或清理受保护目录时按需触发一次性 UAC 提权助手。

## 隔离区备份存在哪里？卸载 unis 本身会删掉备份吗？

隔离区备份保存在 `%LOCALAPPDATA%\unis\backups\`，每份备份均带 SHA-256 校验清单并支持按单项还原。**通过“设置 → 关于 → 从此电脑移除 unis”或 `unis --uninstall` 自卸载时，会刻意保留隔离区备份**，防止误丢重要还原点。

## 有哪些已知边界与限制？

- **不绕过系统内核与 PPL 保护**：无法也不会强行结束 Windows 内核或受保护系统进程。
- **不自动静默删文件**：任何残留清理都必须经过人工预览和明确确认。
- **零遥测**：遇到异常可在 `设置 → 更新与诊断` 点击 **生成诊断报告**，完整检查脱敏后的本地文本后再手动提交 Issue。
