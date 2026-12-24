# 提交与发布

## 提交信息

使用 [Conventional Commits](https://www.conventionalcommits.org/)：

```text
<type>(<scope>): <emoji> <描述>
```

- `type`：`feat`（新功能）、`fix`（缺陷）、`perf`（性能）、`refactor`、`docs`、`test`、`build`、`ci`、`chore`。
- `emoji`：`feat` ✨、`fix` 🐛、`perf` ⚡、`refactor` ♻️、`docs` 📝、`test` ✅、`build` 🔧、`ci` 👷、`chore` 🧹；初始项目基线可用 `chore: 🎉 ...`。
- `scope`：`core`、`platform`、`app`、`ui`、`cli`、`deps`，跨模块可省略。
- 首行写用户能看懂的变化，不超过 72 个字符；正文写原因与影响。
- 破坏性变更：在冒号前加 `!`，并在页脚写 `BREAKING CHANGE: <说明>`。
- 一个提交只做一类事。

## 变更记录

用户可见的变化在 `changes/` 下写一个文件（格式见 [changes/README.md](../changes/README.md)），发布时汇总进 `CHANGELOG.md`。

不需要条目的：纯重构、测试、CI、构建脚本、文档、不影响用户的依赖升级。

条目规则：

- 只写用户在界面上或命令行能感知的变化。
- 一个文件只写一件事，用用户会搜索的词，不写内部实现与路径。
- 本周期内新增功能后的修复并入该功能，只写最终行为；"修复"只列上个版本已存在的问题。
- 破坏性变更写清用户需要做什么。
- 发布时按 Added / Changed / Fixed / Performance / Breaking 汇总，并附 Issue 链接。

## 版本号

- 遵循语义化版本 `主.次.修订`，可带 `-rc.N` 等预发布后缀。
- 1.0 之前：破坏性变更升次版本号；`feat` 升次版本号；其他升修订号。
- 破坏性变更指升级后用户需要额外处理的改动：数据格式不兼容、CLI 参数或 JSON 输出不兼容、卸载项或提权协议变化、删除功能。
- 版本号只在 `Cargo.toml`（workspace）一处定义，由发布脚本修改；其他位置引用。
- 可选：未打标签的构建使用 `+提交数.短哈希` 构建元数据，不参与版本比较。

## 发布流程

1. **准备**：核对 `changes/` 与 `CHANGELOG.md`；更新 `docs/scope.md`、`docs/wont-do.md`、`docs/roadmap.md`；核对 README 与截图。
2. **检查**：在 main 上运行完整检查（`cargo xtask check`）与性能预算检查；在一次性环境验证安装、卸载与升级。
3. **冒烟清单**：
   - 静默安装 → 核对卸载项与安装文件 → 静默卸载 → 核对卸载项与文件移除
   - 从上一版本覆盖安装 → 设置与备份仍在 → 新版本可启动
   - 便携版可直接运行且不写注册表（除设置/日志外）
   - CLI 的 `--json` 输出与退出码符合契约
4. **构建**：x64（后续 ARM64）运行 `powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1` 生成便携 exe 与安装包；脚本输出到 `dist/`，包含 `unis-<版本>-x64.exe`、`unis-<版本>-x64-setup.exe`、`LICENSE` 与 `SHA256SUMS.txt`。可用 `-Version`、`-Iscc`、`-OutputDir` 和 `-SkipBuild` 调整。
5. **签名**：发布前确定是否使用 minisign 签名更新包与校验文件；Authenticode 证书可选，用于减少 SmartScreen 与杀毒软件误报。
6. **发布**：打 `vX.Y.Z` 标签 → 发布工作流校验标签与 `Cargo.toml` 版本一致 → 跑完整检查 → 构建、冒烟 → 创建 GitHub Release，附 SHA-256、更新说明与校验方式。
7. **发布后**：可选跑 VirusTotal 并把结果链接写进 Release 说明；需要时提交 WinGet 清单。

## 安装器

使用 Inno Setup 6.7.4 及以上（原因：内置向导与多语言、6.7 起支持深色模式、Pascal `[Code]` 便于做原子替换与回滚，Arke 已用同一方案验证）。

- 默认当前用户安装到 `%LOCALAPPDATA%\Programs\unis`，不请求管理员；安装对话框提供"为所有用户安装"选项（`PrivilegesRequired=lowest` + `PrivilegesRequiredOverridesAllowed=dialog`）。
- 安装器只写：程序文件、开始菜单快捷方式（可选）、`HKCU\...\Uninstall\{2FB128EA-E184-42FA-B787-C5F180EC001A}_is1` 卸载项；所有用户的安装写 `HKLM` 卸载项。
- 静默安装：`unis-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART`；更新时加 `/NOREDIRECTIONGUARD`（Arke 的 RedirectionGuard 处理）；需要时加 `/LAUNCH`。
- 卸载：Inno 卸载器在删除程序文件前通过 `[UninstallRun]` 运行 `unis.exe --uninstall --quiet`，清理该用户的自有设置、缓存、日志与 IPC 并保留隔离区备份，随后删除程序文件、快捷方式和卸载项；静默参数 `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART`。`--quiet` 不提示也不启动 Inno；用户直接运行 `unis --uninstall` 时，安装版确认后启动同目录 `unins000.exe`，便携版只清理自有数据并提示手动删除 exe。
- 升级覆盖安装不会运行旧卸载器；设置与备份位于安装目录之外，升级后保留，卸载项由安装器更新。
- 一次性环境或 CI 可运行 `scripts\smoke-install.ps1`（须设置 `UNIS_DISPOSABLE_MACHINE=1`）验证静默安装、覆盖安装保留设置与备份、静默卸载清理数据并保留备份，以及便携版不写卸载项；`.github/workflows/smoke.yml` 手动或每晚执行同一流程。
- 安装器与卸载器均支持 SHA-256；启用更新签名后同时提供 minisign 校验文件。
- 不选 NSIS：Tauri 模板可用，但界面与深色模式需要更多手工脚本；Inno 的内置能力更省维护成本。

## 发布渠道

- **nightly/manual**：手动触发，构建但不发布，用于实机验证。
- **rc**：正式版前的候选版本，用于验证升级与兼容。
- **stable**：正式版本。

先只维护 stable；等自动更新落地后再加 nightly/rc。

## 发布前检查清单

- [ ] 所有用户可见变化都有 `changes/` 条目并已汇总
- [ ] 破坏性变更已标注并写明用户操作
- [ ] `docs/` 行为说明与实现一致；`docs/design.md` 同步
- [ ] 完整检查通过
- [ ] 性能预算检查通过（`perf` 工作流，或本地运行 perf 工具后执行 `scripts\check-perf.ps1`）
- [ ] 一次性环境完成安装/卸载/升级冒烟
- [ ] 版本号与标签一致
- [ ] Release 说明、SHA-256 与（若启用）签名齐全

## 许可与第三方声明

- 依赖变化时更新第三方许可声明（后续用 `cargo-about` 生成并嵌入"关于"页）。
- 项目使用 AGPL-3.0-only；发布产物包含完整许可证文本与项目 `LICENSE`。
- 复用 Argus/Arke 的 AGPL 代码时保留原版权与许可声明并登记来源；Arke 的代码还需遵守其 `NOTICE` 的署名、来源与名称条款。
