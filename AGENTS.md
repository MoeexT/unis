# AGENTS.md

给在本仓库工作的 AI 代理（Codex 等）的规则与经验。面向人的说明在 `README.md` 与 `docs/`；本文件只放处处适用的规则，以及"改了什么、验证什么"。

## 先读什么

- 范围与取舍：`docs/scope.md`、`docs/wont-do.md`、`docs/roadmap.md`
- 架构与边界：`docs/architecture.md`
- 删除、备份、提权相关改动：先读 `docs/safety.md`
- 界面改动：先读 `docs/design.md`
- 构建、测试、环境：`docs/development.md`
- 提交、变更记录、发布：`docs/releasing.md`、`changes/README.md`
- 参考项目：`docs/references.md`

`refs/` 下是 Argus 与 Arke 的只读参考克隆，已在 `.gitignore` 中。unis 与它们同为 AGPL-3.0，复用代码在许可上兼容；但仍优先独立实现。若复用，必须保留原版权与许可声明并记录来源；复用 Arke 的代码还须遵守其 `NOTICE` 的署名、来源与名称条款。

## 项目

- unis 是 Windows 卸载工具：Rust + `windows` crate 直接调用 Win32，GPUI 界面，无 WebView。
- 目标系统：Windows 10 1809+ 与 Windows 11；x64 优先，ARM64 随后。
- 定位是个人工具、开源；功能范围只包含列表、卸载、残留扫描、备份还原与 CLI。
- 主进程普通权限运行；只有具体操作才提权。

## 硬性约束

- **测试不碰真实系统**：单元测试与集成测试用内存假实现、`tempfile` 与沙箱根目录（`UNIS_SANDBOX_ROOT`）。需要真实注册表/文件系统的测试标 `#[ignore]`，登记在 `docs/development.md` 的实机测试清单里，只在设了 `UNIS_DISPOSABLE_MACHINE=1` 的一次性机器或 CI 上运行。
- **删除安全**：只删白名单根目录下、经用户确认的路径；删除前先备份到隔离区；不跟随 junction/symlink；不删盘符根、Windows、System32、用户目录根。写测试覆盖边界与拒绝路径。
- **提权边界**：不长期以管理员身份驻留，不安装常驻服务或驱动。提权只通过一次性 `runas` 助手执行白名单操作，助手校验参数，不执行任意命令。
- **线程边界**：UI 线程不做注册表、文件、进程、网络或 MSI 调用；`render` 只绘制；OS 调用集中在 `unis-platform`；纯逻辑放 `unis-core`。
- **数据安全**：不收集遥测；日志不写凭据、账户名、真实用户目录与文件内容；仓库、测试与截图里不出现个人本机信息，测试数据用虚构值（如 Contoso）。
- **不越界**：不改全局 Rust 工具链、linker 或 `RUSTFLAGS`；不覆盖他人未提交改动；未经明确要求不 push、打标签或发布。
- **代码复用合规**：见上文 `refs/` 说明；不得使用 Arke 的名称或 Logo 作为本项目名称或 Logo。
- **构建环境**：Windows 侧用 MSVC 工具链构建、测试与运行 GUI；WSL2 只用于编辑、脚本与文档。

## 验证范围与频率

按改动的实际影响选择最小且充分的验证；同一批改动收敛后集中执行一次。

| 改动 | 默认验证 |
| --- | --- |
| 文档、注释、`docs/` | 核对差异、事实与链接；不跑构建 |
| `unis-core` 逻辑 | `cargo fmt --all --check`、`cargo clippy -p unis-core --all-targets -- -D warnings`、`cargo test -p unis-core` |
| `unis-platform` | 相关 crate 的 fmt/clippy/test + 沙箱集成测试；涉及真实系统行为的运行登记的实机测试 |
| `unis-app` | 相关 crate 的 fmt/clippy/test；涉及任务/提权/卸载流程的沙箱测试 |
| `unis-ui` | 相关 crate 的测试 + 对应 GPUI 步骤文件/截图；核对 100–200% 缩放与中英文 |
| `unis-cli`、参数解析、JSON 输出 | CLI 契约测试（参数、输出 schema、退出码） |
| 依赖、工具链、构建脚本 | `cargo fmt/clippy/test`、`cargo audit`、`cargo deny check`、`cargo shear`；更新第三方声明 |
| CI、发布脚本 | 本地运行对应脚本；发布流程按 `docs/releasing.md` 的清单核对 |

- 完整检查（`cargo xtask check`，落地后定义）只在公共接口、数据格式、依赖或构建链大改，以及发布前运行。
- 验证通过后，在回复里写清跑了什么、没跑什么及原因，不写入提交信息正文。

## 提交与变更记录

- 使用带 emoji 的 Conventional Commits：`<type>(<scope>): <emoji> <描述>`。`type` 用 `feat`（✨）、`fix`（🐛）、`perf`（⚡）、`refactor`（♻️）、`docs`（📝）、`test`（✅）、`build`（🔧）、`ci`（👷）、`chore`（🧹）；初始项目基线可用 `chore: 🎉 ...`。`scope` 用 `core`、`platform`、`app`、`ui`、`cli`、`deps`，跨模块可省略。
- 首行写用户能看懂的变化；正文写原因与影响；破坏性变更加 `!` 并写 `BREAKING CHANGE:`。
- 一个提交只做一类事。功能、附带重构与文档分开提交。
- 用户可见变化在 `changes/` 下加一条（格式见 `changes/README.md`）；行为变化同步更新 `docs/`；设计变化同步 `docs/design.md`。

## 约定

- 与用户交流使用用户语言；代码、注释、日志、测试名用英文；界面文案后续统一进 `locales/`。
- 代码注释解释原因，不复述实现。`unsafe` 块只做一件操作并写 `// SAFETY:`。
- 不新增 `mod.rs`；锁使用 `parking_lot`；不提交 `todo!`/`dbg!`/调试 `println!`。
- 改动涉及行为时，同步更新用户文档与 `changes/`，不要等发布前补。
- 新增依赖前先确认能在 Windows 10 1809+、x64 与 ARM64 上构建；优先纯 Rust 与 AGPL 兼容的宽松许可（MIT/Apache-2.0/BSD）。
