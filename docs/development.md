# 开发指南

## 环境要求

- 构建与运行：Windows 10 1809+ 或 Windows 11（x64）
- Rust stable，MSVC 工具链（`stable-x86_64-pc-windows-msvc`）
- Visual Studio Build Tools 2022（C++ 生成工具与 Windows SDK）
- 可选工具：Inno Setup 6.7.4+（打安装包）、`cargo-nextest`、`cargo-shear`、`cargo-deny`、`typos-cli`
- WSL2 只用于编辑、脚本与文档；构建、测试与 GUI 运行在 Windows 侧
- `rust-toolchain.toml` 固定 `stable` 通道与 `rustfmt`、`clippy` 组件

## Windows 工具链（按需安装）

以管理员身份打开 PowerShell，按需执行：

```powershell
winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
winget install --id Rustlang.Rustup -e
winget install --id JRSoftware.InnoSetup -e
rustup default stable-x86_64-pc-windows-msvc
```

- 安装 Build Tools 需要管理员权限与 UAC 确认。
- 代码落地时把仓库放到 Windows 文件系统（例如 `C:\Users\<name>\projects\unis`），不要在 WSL 的 `\\wsl.localhost\...` 路径上编译，避免跨文件系统 I/O 拖慢构建。
- 纯逻辑 crate 可以在 WSL 里用 `cargo test -p unis-core` 快速迭代；涉及 `windows`、GPUI 或 GUI 的构建与测试回到 Windows。

## 常用命令

```bash
cargo run -p unis                  # 启动 GUI
cargo run -p unis -- list --json   # CLI
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1  # 便携版与安装器
$env:UNIS_DISPOSABLE_MACHINE = '1'; powershell -ExecutionPolicy Bypass -File scripts\smoke-install.ps1 -SetupPath dist\old\unis-0.1.0-x64-setup.exe -UpgradeSetupPath dist\new\unis-0.2.0-x64-setup.exe -PortablePath dist\new\unis-0.2.0-x64.exe
cargo build --release --locked -p unis --bin unis
cargo run --release --locked -p unis-app --example perf -- --unis-exe target\release\unis.exe --output target\perf-report.json
powershell -ExecutionPolicy Bypass -File scripts\check-perf.ps1  # 与 .github\perf\budgets.json 对比
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo audit
cargo deny check
cargo shear
typos
```

完整检查入口后续由 `cargo xtask check` 统一（fmt、clippy、测试、审计、无用依赖、拼写、文案与文档检查）。在它落地前按上表逐项运行。`scripts\smoke-install.ps1 -ValidateOnly` 可在不修改系统的前提下核对脚本与输入路径；真实安装冒烟只在一次性机器或 CI 上执行。

在 WSL 中可运行 `cargo test -p unis-core`、`cargo clippy -p unis-core -p unis-platform -p unis-app -p unis-cli --all-targets -- -D warnings`、`cargo test -p unis-cli`；`unis-ui` 与 `unis` 可执行文件依赖 GPUI，需在 Windows 侧构建与运行。

## 验证分级

完整规则见 [AGENTS.md](../AGENTS.md#验证范围与频率)。核心原则：

- 只跑与改动相关的最小充分检查，同一批改动收敛后集中跑一次。
- 文档改动核对事实与链接即可，不跑构建。
- 涉及公共接口、数据格式、依赖或构建链的改动，以及发布前，跑完整检查。
- 回复中写清跑了什么、没跑什么及原因。

## 测试策略

### 单元测试（`unis-core`）

- 覆盖 `UninstallString` / `QuietUninstallString` 解析、MSI ProductCode 提取、注册表路径与 64/32 视图规则；Windows 路径规范化与拒绝边界；受保护路径、重解析点、白名单来源与归属证据的残留分类；快照计划去重、文件与注册表快照差异；残留预览的分组与去重、默认选择（可安全清理默认选中、需确认默认不选、受保护不可选）、选择摘要与嵌套路径空间去重；占用模型与判定（进程按 PID 与启动时间去重排序、未检查/截断/失败保持未知、目录占用、重复观察合并、注册表项不适用）；备份清单序列化、路径与去重校验、注册表导出文本与 SHA-256。
- 夹具放在 `fixtures/`，使用虚构名称（Contoso）与合成数据，不含真实机器信息。

### 平台层测试（`unis-platform`）

- 通过 trait 注入内存注册表、临时目录与假进程；不在单元测试里写真实注册表或删真实文件。进程等待循环验证取消信号在轮询间隔内停止等待，且不终止目标进程。
- 文件快照在临时目录中验证嵌套文件、缺失根、条目/深度上限，以及目录 junction 不被跟随；注册表快照的真实读取只放在下方实机测试清单中。
- 占用检测在临时目录中验证嵌套文件收集、重解析点不跟随、条目/深度/时间上限、目录句柄探测与 Restart Manager 失败二分拆分；真实 Restart Manager 查询只放在下方实机测试清单中。
- 备份与还原在临时目录与内存假实现中验证文件/目录往返（含空目录与只读文件）、覆盖与冲突、强制复制回退、锁定源项回滚、受保护路径与 junction 拒绝、篡改清单/payload 拒绝、数量上限，以及清理前已消失的目标被跳过、全部消失时不创建空备份并报告无需清理。备份取消在临时目录验证取消后回滚已完成目标并报告进度、单目标处理中取消不移动源项、回滚不完整时保留暂存目录；应用层验证观察者转发阶段与完成数、跳过数量与无需清理结果、占用检查前后取消不启动备份、占用阻止与回滚状态透传。
- 界面设置：在临时目录验证默认路径（优先 `UNIS_SANDBOX_ROOT`，否则 `%APPDATA%\unis`）、缺省与损坏/超限回退、逐字段容错、列宽限制、原子保存往返与重置幂等；不读写真实用户设置。
- 自卸载：在临时目录验证沙箱与按用户路径解析、非法/相对基目录拒绝、白名单目标校验、文件类型与根/子项 junction 拒绝且不触及链接外文件、保留非空备份区与无关文件、可重复清理，以及只识别同目录普通 `unins000.exe`；启动 Inno 卸载器由 CLI 假后端覆盖，不在测试中运行真实卸载器。
- 残留扫描用例验证已安装应用快照、未安装应用按名称或注册表 id 的候选扫描（名称匹配全部归入需确认）、非法名称不触发快照，以及预览默认选择；卸载后扫描在提供基线时复用同一计划并保留快照差异，基线缺失或采集失败时退化为独立扫描。
- 需要真实系统调用的测试标 `#[ignore]`，登记到下方"实机测试清单"。
- 沙箱约定：测试通过 `UNIS_SANDBOX_ROOT` 把设置、日志、备份与 IPC 目录重定向到临时目录；`UNIS_DISPOSABLE_MACHINE=1` 是运行真实安装/卸载/删除测试的开关。

### 集成与实机测试清单

只在一次性机器或 CI 上运行，且必须设 `UNIS_DISPOSABLE_MACHINE=1`：

- 真实 MSI 的静默卸载与退出码（含 3010/1603）
- 真实 MSI 产品只读枚举（`unis_platform::msi::system::tests::enumerates_real_msi_products`）
- 真实 EXE 卸载器的交互/静默路径与 UAC 取消
- 真实注册表 64/32 视图枚举与 HKLM/HKCU 卸载项读取
- 真实注册表只读快照读取（`unis_platform::snapshot::tests::captures_real_registry_key`）
- 真实注册表备份与还原（`unis_platform::backup::tests::windows_tests::backs_up_and_restores_a_real_registry_key`）
- 真实注册表中缺失键值按无需清理处理（`unis_platform::backup::tests::windows_tests::treats_missing_registry_keys_and_values_as_nothing_to_do`）
- 真实文件删除（长路径、只读、junction/symlink 拒绝）与还原
- Restart Manager 占用检测（`unis_platform::occupancy::system::tests::queries_real_restart_manager_for_idle_temp_file`）
- 提权助手白名单与拒绝路径

新增实机测试时把完整路径登记在本节；非 `#[ignore]` 的子进程辅助测试不用登记。

### CLI 契约测试（`unis-cli`）

- 覆盖参数解析、人类可读输出与 `--json` schema、退出码（`0`、`1602`、`183`，卸载另含 `3010`/`1641`/`1603` 与取消等待的 `1602`/`wait_cancelled`）。
- 通过假后端验证 `scan` 的分组预览、默认选择、`--include-review`、`--dry-run`、`--yes` 与无选中项时不确认、清理前目标全部消失时不创建备份并以成功退出、部分跳过时输出跳过数量，以及 `restore` 的冲突退出码、`--overwrite` 与 `--dry-run`；`uninstall` 验证基线先于卸载器采集、成功后（含需重启）的残留摘要与 `--json` 扩展字段、基线缺失回退、失败不扫描、取消等待不扫描以及扫描失败不改变卸载结果；测试不触发真实清理或还原。
- `--uninstall` 契约覆盖参数互斥与依赖、安装版确认后启动同目录 Inno 卸载器、便携版确认后清理自有数据、`--quiet` 无提示且不启动卸载器、`--dry-run` 不清理、`--json` schema 与保留备份字段、拒绝确认返回 `1602`、非交互缺少 `--yes` 报错以及清理失败退出错误；测试使用假后端，不触碰真实用户数据。

### UI 测试

- `unis-ui` 的 `#[gpui_kit::test]` 无头测试通过内存假数据覆盖后台加载、搜索与清除筛选、系统组件与更新开关、排序、后台图标加载与头像回退、中英文与主题切换、键盘焦点、错误重试、空状态，以及 100/125/150/200% 缩放下 900×560 的最小布局；残留预览另覆盖三类分组、默认选择与勾选、受保护项禁用、清空与恢复默认、空状态、中英文与深色主题、快照对比摘要以及缩放布局。卸载、清理与备份流程通过假动作后端覆盖卸载模式与命令预览、后台执行与结果分支、进度弹窗的阶段与 PID 更新、取消等待按钮与取消中状态、取消等待不触发扫描、基线采集先于卸载、成功后带基线扫描、基线缺失回退、残留清理二次确认与错误回退、清理进度弹窗的阶段与完成数更新、取消清理中状态与 Esc 不关闭、取消结果回残留预览并说明进度与回滚状态、回滚不完整提示暂存目录、取消与备份发布竞态时报告成功、清理目标全部消失时提示无需清理且不创建备份、部分目标已消失时在成功结果中说明跳过数量、键盘 Delete/Esc、备份列表/空态/错误重试、还原冲突显式覆盖、删除确认及缩放布局。运行：`cargo test -p unis-ui --locked`。
- 设置持久化通过内存假设置后端覆盖启动加载并应用语言/主题/系统项/列宽、设置弹窗内修改与恢复默认、标题栏开关保存、列宽越界限制与恢复默认、读写错误回退、Esc 关闭与焦点限制、设置弹窗在 100/125/150/200% 缩放下不超出 900×560；窗口较矮时滚动弹窗正文可到达列宽重置并生效。
- `UNIS_LANG=en` 可作为没有保存语言偏好时的默认界面语言，未设置或无法识别时使用 zh-CN；标题栏语言与主题按钮、设置弹窗的修改会保存并在下次启动恢复（主题“跟随系统”会响应 Windows 外观变化）。
- 界面步骤文件放 `tools/unis-probe/steps/*.json`（格式与状态字段见 `tools/unis-probe/README.md`，布局参考 Argus）：窗口尺寸、操作序列、等待、断言与截图名。探针工具落地前它们是场景规格，由无头测试与人工核对保持同步。
- 详情面板覆盖安装位置、卸载命令与静默卸载命令的整值复制与可读名称，以及值为空时隐藏对应的复制按钮；最小布局场景同时核对五列显示宽度之和不超过列表宽度、且每列不低于最小宽度。
- 本地视觉核对：`cargo build -p unis --features driver` 后以 `GPUI_KIT_DRIVER=stdin`、`GPUI_KIT_DRIVER_SIZE=1200x760`、`UNIS_SANDBOX_ROOT=target\ui-sandbox` 启动调试版，从标准输入发送 `wait`、`click`、`resize`、`drag`、`screenshot`、`quit` 等驱动命令。`driver` 只在带调试断言的构建中生效，release 构建忽略它。`UNIS_SANDBOX_ROOT` 只重定向设置、图标缓存、备份与 IPC，不改变已安装清单的来源；用真实清单截出的画面含本机信息，只能留在 `target/` 本地查看，不提交、不贴进文档或 Issue，场景与文档截图使用虚构数据。
- 只截取 unis 自己的窗口；在 CI 无显卡环境使用软件渲染时，允许固定容差。
- 视觉改动附改动前后截图，注明主题、缩放、语言与窗口尺寸。

### 性能

`crates/app/examples/perf.rs` 在 release 下用合成夹具测量并输出 JSON 报告（`schema: 1`、`profile: synthetic-release`）：

- CLI 首次启动（`unis --version` 的第一个样本，刚构建后通常为冷缓存）与热启动（后续样本中位数）
- 5000 条合成安装项的映射加载与查询排序耗时
- 临时目录中 10000 个文件的残留快照采集与预览构建耗时
- 200 个文件的隔离区备份与还原耗时

夹具规模记录在报告的 `fixtures` 中。`.github/perf/budgets.json` 保存各项毫秒预算与夹具规模；`.github/perf/baseline.json` 保存一台 Windows 11 x64 开发机上的参考基线，仅用于对照，不参与判定。`scripts\check-perf.ps1` 校验报告与预算的 schema、profile 和夹具规模，逐项对比预算，超预算时以非零退出码失败；`-SummaryPath` 可追加 Markdown 表格。

- 本地对比：按"常用命令"构建 release、运行 perf 工具，再执行 `scripts\check-perf.ps1`；报告默认写到 `target\perf-report.json`（已忽略）。
- 刷新基线：重新运行 perf 工具，把报告中的 `fixtures` 与 `metrics` 复制到 `.github/perf/baseline.json`，并更新 `recorded_on` 与 `environment`。
- 调整预算：只改 `.github/perf/budgets.json`，在提交说明里写清原因；夹具规模变化时同步更新其中的 `fixtures`。
- 预算相对本地基线留有数倍余量以吸收 CI runner 波动；5000 条加载预算与 [scope.md](scope.md) 的 1 秒验收口径一致。超预算时先排查环境波动，再决定优化或调整预算。

## 代码约定

- 注释解释原因，不复述代码；标识符、日志、测试名用英文。
- `unsafe` 块只做一件操作，并写 `// SAFETY:` 说明成立条件。
- 不新增 `mod.rs`；锁使用 `parking_lot`；不提交 `todo!`、`dbg!`、调试用 `println!`。
- `unis-core` 不依赖 `windows`、`gpui`、`unis-app`；`unis-ui` 不依赖 `unis-platform`。
- 平台能力不返回"假成功"；失败带错误类型与原因，由应用层转成用户文案。

## GPUI 与上游

- 锁定 GPUI / `gpui-kit` 版本；升级单独提交，不与功能混在一起。
- 需要打补丁时，把上游副本放 `third_party/`，改动导出为 patch 文件，并用 `cargo xtask gpui-patches check` 校验（参考 Arke 的 `third_party/README.md`）。
- GPUI 的 Windows 平台问题（IME、DPI、帧调度、无障碍）优先在补丁集中管理，不散落在业务代码。

## CI 与工作流

- `ci.yml`：PR 与 main 上跑 fmt、clippy、测试、`cargo audit`、`cargo deny`、`typos`、构建。
- `smoke.yml`（手动或每晚）：在一次性 Windows 环境构建两个版本并运行 `scripts\smoke-install.ps1`，验证静默安装、卸载项与文件、覆盖安装保留设置和备份、静默卸载清理与备份保留、便携版不写卸载项。
- `perf.yml`（手动或每晚）：构建 release，运行 `unis-app` 的 `perf` 示例生成合成夹具报告，再用 `scripts\check-perf.ps1` 对比 `.github/perf/budgets.json`；超预算失败，结果表格写入 job summary。
- 后续还需补充夜间或手动工作流中的实机测试与 UI 冒烟。
- 发布工作流：校验标签与版本，完整检查，构建 x64（后续 ARM64），生成安装包与便携版，跑安装/卸载冒烟后发布。细节见 [releasing.md](releasing.md)。
- 工作流中的 action 固定到 commit SHA；只有发布 job 有写权限。
