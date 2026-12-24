# changes/

每个**用户可见**的变化在实现时写一个文件，发布时汇总进 `CHANGELOG.md`。

不需要写条目的改动：纯重构、测试、CI、构建脚本、文档、依赖升级（除非影响用户）。

## 格式

文件名：`<unix 时间戳>-<短横线 slug>.md`，例如 `1797999999-quiet-msi-uninstall.md`。

```md
---
kind: feature
area: uninstall
issues: [12]
---

静默卸载 MSI 程序时直接调用 msiexec，不再弹出交互窗口。
```

- `kind`：`feature`、`fix`、`perf`、`breaking` 之一。
- `area`：`inventory`、`uninstall`、`leftover`、`backup`、`cli`、`ui`、`build` 之一。
- `issues`：相关 Issue 编号，可省略；不写进用户可见文字。
- 正文：一到两句用户能看懂的话，写用户会搜索的词，不写内部实现与文件路径。
- 一个文件只写一件事；同一功能后续的修复并入原条目，只写最终行为。
