# unis-probe 场景

`steps/*.json` 描述界面的可执行场景。外层结构与 Argus 的 `window-probe` 对齐：`about`、`window`、`steps`；每个步骤可包含 `control`、`wait`、`inspect`、`label`、`expect`、`capture`。探针程序尚未落地，当前场景同时作为无头 GPUI 测试与人工视觉核对的清单，改动界面时同步维护。

## 当前字段

- `window`：逻辑窗口尺寸 `[宽, 高]`。
- `fixture`：`inventory` 表示使用虚构的内存程序清单（Contoso、Fabrikam、系统组件、更新各一条），`inventory-icons` 在同一清单上为 Contoso 提供有效图标、Fabrikam 缺图以核对首字母回退；`leftover-preview` 使用虚构的残留报告（可安全清理的安装目录 2 MB 与卸载注册表项各一条、需确认的应用数据目录 4 KB、受保护的重解析点 1 KB）。不读取真实注册表、不扫描真实系统，不把真实机器数据带进场景或截图。
- `control`：
  - `query`：替换搜索框内容。
  - `showSystemAndUpdates`：切换“显示系统组件与更新”。
  - `click`：点击带 `test_support()` 的控件标识，例如 `clear-filters`、`language-toggle`、`theme-toggle`。
  - `locale`：切换当前场景的语言（`zh-CN` 或 `en`），用于没有标题栏语言按钮的组件场景。
  - `theme`：`light` 或 `dark`。
  - `keys`：按顺序发送按键，例如 `enter`、`ctrl-f`。
  - `windowScale`：切换窗口缩放因子，例如 `1.25`。
- `inspect`：
  - `inventory`：可见行数、总数、隐藏数、可见 ID、选中项、语言、主题、焦点、已加载图标 ID 与头像回退 ID。
  - `layout`：搜索框、列表与详情面板的区域尺寸及是否重叠。
  - `leftover`：应用名、三类分组的条目数量、已选择数量（总计/可安全清理/需确认）、预计字节数、受保护项是否可选与是否被选中、语言与主题。
- `expect`：从 `inspect` 结果中核对的值；`capture` 只截取 unis 自己的窗口，且使用虚构数据。

## 已有场景

- `inventory-browse.json`：加载、搜索、空结果、清除筛选、显示系统组件与更新、键盘焦点。
- `inventory-icons.json`：后台图标加载、缺图回退、中英文与浅色/深色主题。
- `inventory-locale-theme.json`：中英文与浅色/深色主题在 900×560 下的切换。
- `inventory-scales.json`：100/125/150/200% 缩放下的最小布局。
- `leftover-preview.json`：残留预览的三类分组、默认选择、需确认项勾选、受保护项禁用、清空与恢复默认、中英文与浅色/深色主题。
