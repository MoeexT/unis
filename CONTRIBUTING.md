# 参与贡献

感谢关注 unis。提交前请先看 [docs/scope.md](docs/scope.md) 与 [docs/wont-do.md](docs/wont-do.md)。

## 报告问题与提建议

- 一个 Issue 只写一个问题或一个需求，使用仓库的 Issue 表单。
- 提功能建议前先搜索已有 Issue，并确认不在 [docs/wont-do.md](docs/wont-do.md) 中。
- 缺陷报告请写明复现步骤、期望结果、Windows 版本与内部版本号、unis 版本、安装方式（便携版/安装版）与架构。
- 日志请先检查不含用户名、个人路径与凭据；安全问题不要公开提交，走 GitHub 私密漏洞报告。

## 拉取请求

- 1.0 之前不接受外部拉取请求，请通过 Issue 反馈问题与建议；维护者自己的改动按以下要求执行。
- 较大的改动（新功能、架构调整、新增依赖）请先开 Issue 讨论方向。
- 一个 PR 只处理一件事；说明改动概述、原因、思路、影响与验证记录。
- 界面改动必须附实际运行截图，注明主题、窗口尺寸与缩放；涉及交互或动画时附录屏或连续帧。
- 行为变化需附测试，并更新对应文档与 `changes/` 条目。
- 使用 AI 辅助编写时，在正文中注明模型名称与版本。
- 提交信息遵循 Conventional Commits，格式与发布流程见 [docs/releasing.md](docs/releasing.md)。

## 开发

环境、命令、测试策略与验证分级见 [docs/development.md](docs/development.md) 与 [AGENTS.md](AGENTS.md)。

## 许可

项目使用 [GNU Affero General Public License v3.0 only](LICENSE)（AGPL-3.0-only）。提交的贡献按同一许可授权。
