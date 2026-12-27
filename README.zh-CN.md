<p align="center">
  <img src="assets/unis.svg" width="76" height="76" alt="unis 图标" />
</p>

<h1 align="center">unis</h1>

<p align="center">
  <strong>开源原生 Windows 卸载工具 · Rust + GPUI · 无 WebView · 零遥测</strong><br />
  <a href="README.md">English</a> | 简体中文
</p>

<p align="center">
  <img src="docs/screenshots/appearance-motion/appearance-inventory-zh-light.png" width="48%" alt="unis 浅色界面" />
  <img src="docs/screenshots/appearance-motion/appearance-inventory-en-dark.png" width="48%" alt="unis 深色界面" />
</p>

---

## 为什么选择 unis？

| 能力 | Windows 系统设置 | unis |
| --- | --- | --- |
| 原生轻快界面（无 WebView/Electron） | UWP/WinUI | 纯 Rust + GPUI（硬件加速，失败自动回退 WARP 软件渲染） |
| 卸载后残留预览与前后快照对比 | 无 | 支持文件、快捷方式、注册表、文件关联、COM、服务、自启项与计划任务 |
| 默认先备份到隔离区 + 逐项还原 | 无 | 默认开启隔离区备份，随时按单条或整批还原 |
| 弹窗 / 快捷方式 / 文件归属定位 | 无 | 十字准星拾取桌面弹窗、拖入 `.lnk`/`.exe` 并扫描全部关联项 |
| 批量队列卸载与同批捆绑提示 | 无 | 非阻塞 `TaskBoard` 顺序队列 + 同发布者同期安装关联提示 |
| 真实磁盘占用拆解 | 仅估算值 | 后台只读统计，拆分为程序本体、用户数据与缓存日志 |
| 商店 / MSIX 应用 | 内置 | 独立标签页展示；默认跳转 Windows 设置，可在设置中显式解锁应用内移除 |
| 命令行与只读本地 MCP | 无 | 配套 `unis.com` 终端入口 + 按需启动的 stdio 只读 `unis mcp` |
| 遥测 / 广告 / 后台常驻服务 | 系统诊断 | **零遥测、无广告、无常驻服务**，启动默认普通权限 |

## 下载与校验

请**仅**从官方渠道获取：[GitHub Releases](https://github.com/MoeexT/unis/releases)、WinGet 或 Scoop：

| 分发形式 | 支持架构 | 说明 |
| --- | --- | --- |
| **安装版**（`unis-x64-setup.exe` / `unis-arm64-setup.exe`） | Windows 10 1809+ / 11（x64 & ARM64） | 默认安装到当前用户目录（无需 UAC），附带 `unis.com` 与可选 PATH 任务 |
| **便携版**（`unis-x64.exe` / `unis-arm64.exe`） | Windows 10 1809+ / 11（x64 & ARM64） | 单文件绿色运行，命令行调用自动附加父终端 |
| **WinGet** | x64 & ARM64 | `winget install MoeexT.unis` |
| **Scoop** | x64 & ARM64 | `scoop install packaging/scoop/unis.json` |

可通过 `SHA256SUMS.txt` 或 `gh attestation verify .\unis-<version>-x64.exe -R MoeexT/unis` 校验安装包真伪。详见 [SECURITY.md](SECURITY.md) 与 [PRIVACY.md](PRIVACY.md)。

## 核心特性

- **分层安全模型**：系统底层硬红线（盘符根、`%SystemRoot%`、`System32`/`SysWOW64`、`Program Files` 根、用户目录根以及符号链接/联接点）**始终无条件保护**。高级用户可在 **设置 → 安全与高级** 中显式解锁系统组件卸载、非白名单路径清理、占用进程终止与应用内商店包移除，所有高风险操作均带有醒目危险警告且绝不默认勾选。
- **全面卸载与深度洞察**：支持普通/静默卸载、常见安装器（NSIS/Inno/WiX/InstallShield/Squirrel）静默参数只读推断、引导强力移除损坏条目、Authenticode 签名状态展示、Restart Manager 占用进程检查与重启删除（`MoveFileExW`）、零后台重现提醒与自定义忽略列表。
- **可观测性与稳定性**：`%LOCALAPPDATA%\unis\logs\` 有界脱敏轮转日志、Panic/SEH 崩溃捕获、应用内“报告问题”脱敏诊断包预览、WARP 图形异常自动回退、启动自愈残留临时目录、显式数据版本迁移与带 Minisign 验签防降级机制的更新检查。
- **命令行与本地 AI 集成**：完整支持 `list`、`info`、`ecosystems`、`exclusions`、`uninstall`、`scan`、`restore`、`history`、`owner`、`update`、`--uninstall` 与按需只读 `unis mcp`。

## 使用文档

- [快速上手指南（Quick Start）](docs/quick-start.md)
- [常见问题解答（中文 FAQ）](docs/faq.zh-CN.md) | [FAQ (English)](docs/faq.md)
- [键盘快捷键参考](docs/keyboard.md)
- [安全策略与校验指南](SECURITY.md)
- [隐私声明](PRIVACY.md)

## 本地开发验证

```powershell
cargo xtask check
```

## 开源协议

基于 [GNU Affero General Public License v3.0 only](LICENSE)（`AGPL-3.0-only`）开源，第三方许可声明见 [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md)。
