# 参考项目与取舍

本地只读参考克隆在 `refs/Argus`（[Ray-lea/Argus](https://github.com/Ray-lea/Argus)）与 `refs/Arke`（[Koimsurai/Arke](https://github.com/Koimsurai/Arke)），已在 `.gitignore` 中。本项目与它们同为 AGPL-3.0，复用代码在许可上兼容，但仍优先学习做法与公开 API、独立实现；复用需保留声明并遵守 Arke 的 `NOTICE` 条款。

## 采用的做法

| 做法 | 来源 | 在 unis 的落点 |
| --- | --- | --- |
| Rust + `windows` crate + GPUI，单 exe 原生应用 | Argus / Arke | [architecture.md](architecture.md) |
| 按目录的 `AGENTS.md`、验证分级表与"改了什么→做什么" | Argus | [AGENTS.md](../AGENTS.md)、[development.md](development.md) |
| 源码检查作为策略（主题 token、文案、分层边界） | Arke | 后续 `unis-ui` 测试与 `unis-platform` 边界检查 |
| 变更按文件映射到检查（`verify`） | Argus | 后续 `cargo xtask verify` |
| UI 步骤文件：操作序列 → 断言与截图 | Argus | 后续 `tools/unis-probe/steps/` |
| 性能基线与预算（exe 体积预算以后评估） | Arke | `.github/perf/`、`perf.yml` |
| 一次性环境做安装/卸载/升级冒烟 | Argus | 后续夜间/手动工作流 |
| 测试用沙箱根目录，绝不碰真实用户文件 | Arke | `UNIS_SANDBOX_ROOT`、`UNIS_DISPOSABLE_MACHINE` |
| "系统改动契约"文档 | Arke `docs/system-changes.md` | [safety.md](safety.md) |
| changeset：一句用户能看懂的话 + 元数据 | Arke | [changes/README.md](../changes/README.md) |
| 单人项目先只收 Issue，保持代码质量可控 | Arke | [CONTRIBUTING.md](../CONTRIBUTING.md) |
| GPUI 补丁保存为 patch 文件并自动校验 | Arke / Argus | [development.md](development.md#gpui-与上游) |
| 不提供常驻特权服务，按操作提权 | Argus 的特权服务复杂度作为反例 | [safety.md](safety.md) |
| AGPL-3.0-only 许可 | Argus / Arke | [LICENSE](../LICENSE) |
| Inno Setup 6.7.4+ 安装器与静默卸载流程 | Arke | [releasing.md](releasing.md#安装器) |

## 明确不照搬

- **OpenSpec / 独立 PRD**：改用 `docs/` + `changes/` + 可执行场景；理由见 [wont-do.md](wont-do.md)。
- **常驻 LocalSystem 服务与驱动**：Argus 为任务管理器做过，成本与攻击面不适合卸载工具。
- **15+ 个 CI 工作流与多语言文档矩阵**：起步阶段只保留必要检查，等社区规模上来再加。
- **插件系统、安装追踪、多用户审计**：暂不在范围内。
- **大量 UI/硬件特化代码**：unis 只针对卸载场景，不追求功能数量。

## 参考入口

- Argus：`refs/Argus/AGENTS.md`、`refs/Argus/docs/development/release.md`、`refs/Argus/docs/not-planned.md`、`refs/Argus/tools/window-probe/`、`refs/Argus/scripts/lib/verify.mjs`
- Arke：`refs/Arke/CONTRIBUTING.md`、`refs/Arke/docs/design.md`、`refs/Arke/docs/system-changes.md`、`refs/Arke/.changeset/README.md`、`refs/Arke/.github/workflows/`
