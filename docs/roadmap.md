# 路线图

只列已确定方向的工作。已拒绝的需求见 [wont-do.md](wont-do.md)，当前范围见 [scope.md](scope.md)。

## M0 流程与脚手架

- [x] 范围、非目标、架构、安全边界、开发与发布规则
- [x] Issue 表单、PR 模板、`changes/` 约定
- [x] Cargo workspace（core / platform / app / ui / cli / unis）与最小 GPUI 窗口代码
- [x] CI 骨架
- [x] 在 Windows 上构建并运行最小窗口
- [ ] 发布流程骨架

## M1 列表与卸载

- [x] 注册表枚举：HKLM/HKCU、64/32 位视图、WOW6432Node
- [x] MSI 产品枚举与去重
- [x] 列表、搜索、排序、图标与详情
- [x] 卸载计划：解析 UninstallString / QuietUninstallString / MSI ProductCode
- [x] 卸载执行：交互、静默、提权、退出码、超时、进度与取消等待
- [x] CLI：`list`（`--json`、`--all`）
- [x] CLI：`uninstall`
- [x] 界面设置：语言、主题、系统项筛选与列宽持久化

## M2 残留扫描与备份

- [x] 残留规则与卸载前后快照
- [x] 残留预览与分类
- [x] 占用检测（Restart Manager）
- [x] 隔离区备份、清单与还原
- [x] CLI：`scan`、`restore`

## M3 交付

- [x] 便携 exe 与安装器
- [x] 卸载项注册与自卸载
- [ ] 静默安装/卸载/升级冒烟
- [ ] 性能基线与预算

## 以后评估

- AppX/MSIX 应用
- ARM64 构建与测试
- 应用内更新与签名
- 安装追踪（Install Tracker）
- 更多界面语言
