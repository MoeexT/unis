# unis

面向 Windows 10 / 11 的开源卸载工具，目标是在日常使用中替代 Uninstall Tool。

> 状态：早期开发中。原生 GPUI 界面已提供已安装程序列表、卸载确认与执行、残留预览与清理、隔离区备份管理与设置；CLI 的 `list`、`uninstall`、`scan`、`restore` 与 `--uninstall` 自卸载也可用；发布脚本可生成便携版与 Inno Setup 安装器。行为与范围以 `docs/` 为准。

## 当前能力

- **已安装程序列表**：注册表（HKLM/HKCU、64/32 位视图）与 MSI，支持搜索、排序、图标和详情
- **卸载**：交互与静默、按需提权、退出码与重启提示
- **残留扫描**：规则匹配 + 卸载前后快照，卸载成功后显示对比摘要，预览后清理
- **备份与还原**：清理前把文件移入隔离区、导出注册表，可还原
- **CLI**：列出、卸载、扫描、还原，支持 `--json` 与静默模式
- **界面**：GPUI，纯 Rust，无 WebView；卸载时显示实时阶段与进程 PID、可取消等待，清理时显示阶段与进度、可取消并如实说明已还原或保留的暂存内容；支持键盘操作、中英文与浅色/深色主题，并在设置中记住语言、主题、系统组件与更新显示和列表列宽
- **交付**：`scripts/build-release.ps1` 生成单文件便携版、Inno Setup 6.7.4+ 安装器（带卸载项与自卸载）、许可证与 SHA-256 清单

## 明确不做

见 [docs/wont-do.md](docs/wont-do.md)。服务与启动项管理交给 [Argus](https://github.com/Ray-lea/Argus)，本项目只做卸载相关能力。

## 文档

- [范围与 MVP](docs/scope.md)
- [路线图](docs/roadmap.md)
- [不做与暂不做](docs/wont-do.md)
- [架构](docs/architecture.md)
- [系统改动与安全边界](docs/safety.md)
- [界面设计规则](docs/design.md)
- [开发指南](docs/development.md)
- [提交与发布](docs/releasing.md)
- [参考项目与取舍](docs/references.md)
- [参与贡献](CONTRIBUTING.md)
- [变更记录格式](changes/README.md)

## CLI

```powershell
unis list --json
unis uninstall "Contoso App" --dry-run
unis uninstall "Contoso App" --silent --yes
unis scan "Contoso App" --dry-run
unis scan "Contoso App" --yes
unis scan "Contoso App" --include-review --yes --json
unis restore 1700000000-1a2b3c4d
unis restore 1700000000-1a2b3c4d --overwrite
unis --uninstall --dry-run
unis --uninstall
unis --uninstall --yes --json
```

`--silent` 使用静默卸载命令，`--yes` 只跳过确认；`--dry-run` 只显示计划。交互或静默执行都会区分成功、需重启、用户取消、超时与失败。执行前会采集只读的卸载前快照；成功后会用同一计划比较卸载后状态并输出残留摘要（`--json` 增加 `leftovers` 字段），但不会自动清理，卸载失败、取消或超时也不会扫描。
默认等待卸载器 30 分钟，可用 `--timeout <秒>` 调整。

`scan` 按应用 id 或名称扫描残留；应用已不在已安装列表中时，按名称或注册表应用 id 继续扫描候选目录与卸载键（名称匹配项归入“需确认”）。默认只选中“可安全清理”项，`--include-review` 额外选中“需确认”项；`--dry-run` 只打印分组预览，清理前需要确认，非交互调用需 `--yes`。清理会先检测占用，再把选中项移入隔离区并输出备份 id；清理前已不存在的选中项会被跳过，若全部都已不存在则不创建备份并提示无需清理。

`restore <备份 id>` 会先校验备份与全部目标；原路径已存在时必须加 `--overwrite`，否则不修改任何目标并返回退出码 `183`；`--dry-run` 只列出目标与冲突。退出码：`0` 成功，`1602` 用户取消，`183` 还原冲突，其他错误为 `1`；卸载另按 `3010`/`1641`/`1602`/`1603` 区分结果。

`--uninstall` 用于卸载 unis 本身：安装版会确认后启动同目录的 Inno 卸载器，卸载器在删除程序文件前调用 `unis.exe --uninstall --quiet` 清理设置、缓存、日志与 IPC 文件；便携版没有卸载器，确认后只清理这些自有数据，便携 exe 需手动删除。两种方式都保留隔离区备份。非交互调用需 `--yes`，拒绝确认返回 `1602`，`--dry-run` 只显示计划；`--quiet` 是安装器使用的无提示钩子，不会启动 Inno 卸载器。

## 开发

环境、构建、测试与验证分级见 [docs/development.md](docs/development.md)。快速检查：

```bash
cargo test -p unis-core
cargo lint
```

## 许可

[GNU Affero General Public License v3.0 only](LICENSE)（AGPL-3.0-only）。
