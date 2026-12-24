# unis

面向 Windows 10 / 11 的开源卸载工具，目标是在日常使用中替代 Uninstall Tool。

> 状态：早期开发中。原生 GPUI 窗口已提供可搜索、筛选、排序并查看详情的已安装程序列表；`unis list --json` 已能合并注册表与 MSI 产品列出已安装程序，`unis uninstall` 已支持计划预览与执行。其余功能仍在实现，行为与范围以 `docs/` 为准。

## 计划中的能力

- **已安装程序列表**：注册表（HKLM/HKCU、64/32 位视图）与 MSI，支持搜索、排序、图标和详情
- **卸载**：交互与静默、按需提权、退出码与重启提示
- **残留扫描**：规则匹配 + 卸载前后快照，预览后清理
- **备份与还原**：清理前把文件移入隔离区、导出注册表，可还原
- **CLI**：列出、卸载、扫描、还原，支持 `--json` 与静默模式
- **界面**：GPUI，纯 Rust，无 WebView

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
```

`--silent` 使用静默卸载命令，`--yes` 只跳过确认；`--dry-run` 只显示计划。交互或静默执行都会区分成功、需重启、用户取消、超时与失败。
默认等待卸载器 30 分钟，可用 `--timeout <秒>` 调整。

## 开发

环境、构建、测试与验证分级见 [docs/development.md](docs/development.md)。快速检查：

```bash
cargo test -p unis-core
cargo lint
```

## 许可

[GNU Affero General Public License v3.0 only](LICENSE)（AGPL-3.0-only）。
