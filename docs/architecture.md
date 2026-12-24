# 架构

## 原则

- 分层清晰、依赖单向：领域逻辑不依赖 UI，也不依赖 Win32
- 所有操作系统调用集中在平台层，可用假实现替换以便测试
- UI 线程不做 IO；大列表使用快照与索引，不逐帧复制
- 破坏性操作（删除、提权）只在应用层编排，并受 [safety.md](safety.md) 约束
- 一个可执行文件同时提供 GUI 与 CLI，共享同一套用例

## Crate 规划

| Crate | 职责 | 依赖 |
| --- | --- | --- |
| `unis-core` | 领域模型（已安装程序、卸载计划、残留项、备份清单、任务状态）、UninstallString 解析、残留规则、快照差异、计划生成；纯逻辑，不依赖 UI 与 OS | 无 |
| `unis-platform` | Win32/WinRT 封装：注册表（含 64/32 位视图）、MSI、Shell 图标、快捷方式、进程与 Restart Manager、文件系统、提权启动、命名管道/临时文件 IPC；对测试提供 trait 与假实现 | `unis-core` |
| `unis-app` | 用例编排：枚举、卸载作业状态机、残留扫描、备份/还原、任务队列（进度、取消）、设置、提权路由；定义端口 | `unis-core`、`unis-platform` |
| `unis-ui` | GPUI 视图、组件、主题、键盘与焦点；只读应用状态、发命令 | `unis-app`、`unis-core` |
| `unis-cli` | 参数解析、JSON 输出、退出码；调用 `unis-app` 用例 | `unis-app`、`unis-core` |

依赖只能向下：`core ← platform ← app ← ui/cli`。`unis-ui` 不直接调用 `unis-platform`；`unis-core` 不依赖 `windows`、`gpui` 或 `unis-app`。

## 进程与权限

- 主进程以普通权限启动，不自动提权，不安装常驻服务。
- 需要管理员权限的操作（运行需要提权的卸载器、删除 HKLM/受保护目录、还原到受保护目录）由应用层构造**白名单请求**，通过 `ShellExecuteExW` 的 `runas` 启动 `unis.exe --elevated <请求文件>`。
- 提权子进程读取请求文件，校验协议版本、应用 ID 与操作类型；卸载时重新枚举注册表并重建命令，只允许机器范围的 HKLM 条目或 MSI，不接受调用方传入的命令行。
- 提权请求与结果文件放在系统已知的 `%LOCALAPPDATA%\unis\ipc\`，使用随机文件名与 `create_new` 打开，限制文件大小并在执行后删除；调用方等待子进程退出并校验结果。
- 主进程与提权子进程不共享内存或单实例状态。

## 数据流

- **枚举**：后台线程调用平台层读取注册表与 MSI，生成不可变的 `Arc<[InstalledApp]>` 快照；UI 只持有索引、筛选与排序状态。
- **卸载作业**：状态机 `Queued → Preparing → Elevating（如需）→ Running → WaitingExit → Done / Failed / Cancelled`；每个状态变化以事件送到 UI 与 CLI。
- **残留扫描**：从应用条目生成目标（安装目录、快捷方式、注册表键等）→ 规则匹配 + 卸载前后快照 → 分类为可安全清理 / 需确认 / 受保护 → 预览 → 备份 → 删除 → 验证 → 报告。
- **备份/还原**：所有删除先生成清单并写入隔离区；还原按清单校验后执行，目标已存在时先确认。

## 平台层要点

- 注册表：显式区分 `KEY_WOW64_64KEY` / `KEY_WOW64_32KEY` 与 `WOW6432Node`；同时读 HKCU 与 HKLM。
- MSI：枚举当前用户可见的机器、每用户托管与每用户非托管上下文，只纳入已安装状态；应用层按 ProductCode 与注册表条目合并，机器范围优先。
- 卸载串：区分 EXE 与 MSI（ProductCode），解析引号、参数与静默参数。
- 占用检测：Restart Manager 分批注册目录内文件并在查询失败时二分拆分，隔离不可读文件；目录用 DELETE 访问的句柄探测补充当前目录占用；不跟随重解析点；单次扫描限制条目、深度与时间；未检查、截断或失败保持“未知”并附原因，注册表项标为不适用。
- 文件删除：`\\?\` 长路径；重解析点只删链接本身；只读属性先清除；失败收集并继续。
- 图标与快捷方式：Shell API / COM，后台线程解码，按内容去重缓存。
- 不引入 WMI；查询失败保持"未知"并给出原因，不编造数据。

## GPUI 策略

- 使用 `gpui-kit`（Apache-2.0）起步，版本锁定；不在业务代码里直接依赖 GPUI 内部细节。
- 只有必须修改 GPUI 时才 fork：放 `third_party/`，改动保存为 patch 文件，并用 `cargo xtask gpui-patches check` 检查（参考 Arke 的做法）。
- 主题 token、通用组件集中在 `unis-ui`；视图不写死颜色与尺寸（见 [design.md](design.md)）。
- 大列表虚拟化绘制；表格行复用；不在 `render` 中构建仅用于比较的状态副本。

## 测试边界

- 解析、规则、清单、差异、状态机在 `unis-core` 用纯单元测试覆盖。
- 平台能力经 trait 注入；测试用内存注册表、临时目录、假进程与假提权。
- 真实系统行为只放在 `#[ignore]` 的实机测试与一次性环境冒烟里；测试绝不写真实用户文件或真实注册表。

## 参考

来自 Argus/Arke 的具体取舍见 [references.md](references.md)。
