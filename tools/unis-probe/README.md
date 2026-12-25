# unis-probe 场景

`steps/*.json` 描述界面的可执行场景。外层结构与 Argus 的 `window-probe` 对齐：`about`、`window`、`steps`；每个步骤可包含 `control`、`wait`、`inspect`、`label`、`expect`、`capture`。探针程序尚未落地，当前场景同时作为无头 GPUI 测试与人工视觉核对的清单，改动界面时同步维护。

## 当前字段

- `window`：逻辑窗口尺寸 `[宽, 高]`。
- `fixture`：`inventory` 表示使用虚构的内存程序清单（Contoso、Fabrikam、系统组件、更新各一条），`inventory-icons` 在同一清单上为 Contoso 提供有效图标、Fabrikam 缺图以核对首字母回退；`leftover-preview` 使用虚构的残留报告（可安全清理的安装目录 2 MB 与卸载注册表项各一条、需确认的应用数据目录 4 KB、受保护的重解析点 1 KB）；`uninstall-flow` 在同一清单上接入内存假动作后端，Contoso 卸载成功后返回该残留报告并由清理动作返回虚构备份；`uninstall-nothing-to-do` 同样返回残留报告，但假清理返回“所选目标已不存在”，用于核对无需清理的提示且不创建备份；`uninstall-cancel` 让假卸载停在等待卸载器退出阶段，用于核对取消等待与 `wait_cancelled` 结果；`uninstall-cleanup-cancel` 让假清理停在移入隔离区的阶段，用于核对清理进度、取消清理中状态与已还原的取消结果；`backups` 提供两个虚构隔离区备份（一个有冲突的 Contoso 备份与一个 Fabrikam 备份）及假还原/删除结果；`settings` 在 `inventory` 清单上接入内存假设置后端，用于核对设置弹窗、即时应用、保存与恢复默认。所有 fixture 都不读取真实注册表、不执行真实卸载、不扫描或修改真实系统，不把真实机器数据带进场景或截图。
- `control`：
  - `query`：替换搜索框内容。
  - `showSystemAndUpdates`：切换“显示系统组件与更新”。
  - `click`：点击带 `test_support()` 的控件标识，例如 `clear-filters`、`language-toggle`、`theme-toggle`、`open-settings`。
  - `locale`：切换当前场景的语言（`zh-CN` 或 `en`），用于没有标题栏语言按钮的组件场景。
  - `theme`：`light` 或 `dark`。
  - `keys`：按顺序发送按键，例如 `enter`、`ctrl-f`。
  - `windowScale`：切换窗口缩放因子，例如 `1.25`。
- `inspect`：
  - `inventory`：可见行数、总数、隐藏数、可见 ID、选中项、语言、主题、焦点、已加载图标 ID 与头像回退 ID。
  - `layout`：搜索框、列表与详情面板的区域尺寸、是否重叠，以及列表五列显示的宽度之和是否不超过列表宽度（`columnsFit`）。
  - `leftover`：应用名、三类分组的条目数量、已选择数量（总计/可安全清理/需确认）、预计字节数、受保护项是否可选与是否被选中、语言与主题。
  - `uninstall`：卸载结果类型、等待 PID、取消中状态、是否已发起残留扫描、语言与主题。
- `expect`：从 `inspect` 结果中核对的值；`capture` 只截取 unis 自己的窗口，且使用虚构数据。

## 已有场景

- `inventory-browse.json`：加载、搜索、空结果、清除筛选、显示系统组件与更新、键盘焦点。
- `inventory-icons.json`：后台图标加载、缺图回退、中英文与浅色/深色主题。
- `inventory-locale-theme.json`：中英文与浅色/深色主题在 900×560 下的切换。
- `inventory-scales.json`：100/125/150/200% 缩放下的最小布局，列表五列全部收进列表宽度且不低于各列最小宽度。
- `leftover-preview.json`：残留预览的三类分组、默认选择、需确认项勾选、受保护项禁用、清空与恢复默认、中英文与浅色/深色主题。
- `uninstall-cleanup.json`：通过假后端验证卸载方式切换、卸载确认、后台执行后的残留预览、清理二次确认、完成后进入备份列表以及中英文/主题切换。
- `uninstall-progress-cancel.json`：在等待卸载器退出时点击“取消等待”，核对取消中状态、不可通过 Esc 关闭、结果说明以及不发起残留扫描。
- `cleanup-progress-cancel.json`：清理残留时核对阶段与完成数、点击“取消清理”后的取消中状态与不可通过 Esc 关闭，以及回到残留预览后的已还原说明且不出现成功通知。
- `cleanup-nothing-to-do.json`：清理前所选残留已被移除时，确认清理后显示“没有需要清理的项目”通知，不报错也不创建备份。
- `backups-restore.json`：验证备份状态入口、备份列表、还原冲突与显式覆盖、永久删除备份的二次确认，以及中英文/深色主题。
- `settings.json`：打开设置弹窗，切换语言、主题与系统组件显示，恢复默认设置，确认关闭与 Esc 后回到搜索框，并核对 100/125/150/200% 缩放。
