---
type: feat
scope: cli
summary_en: Modularize inventory UI, add unified cargo xtask with policy-as-tests, executable unis-probe, Windows UIA scan CI, read-only stdio MCP server (unis mcp), and 1.0 bilingual product documentation
summary_zh: 模块化拆分界面代码、新增 cargo xtask 自动化策略测试、可执行 unis-probe 校验器、Windows UIA 无障碍扫描 CI、只读本地 stdio MCP 服务（unis mcp）与 1.0 双语产品文档
---

- Split `crates/ui/src/inventory.rs` into Rust 2024 sibling modules (`inventory/table.rs`, `inventory/tests.rs`, `inventory/headless_tests.rs`, zero `mod.rs`), cutting `inventory.rs` in half with identical test coverage.
- Added `tools/xtask` (`cargo xtask check|verify|policy|i18n|cycles|changelog|size-budget`) enforcing zero `mod.rs`, crate layer boundaries, acyclic dependencies, semantic theme tokens, zero hardcoded CJK UI strings, and locale key/placeholder parity as unit tests.
- Added executable `tools/unis-probe` validating all 15 scenario files in `tools/unis-probe/steps/*.json`, plus `scripts/uia-scan.ps1`, `.github/perf/size-budget.json`, `.github/workflows/uia-scan.yml`, `.github/workflows/nightly-machine-tests.yml`, and docs-only path filtering + `cargo-shear` in `.github/workflows/ci.yml`.
- Added opt-in read-only local stdio MCP server (`unis mcp`) exposing `list_installed_apps`, `get_app_details`, `list_operation_history`, `lookup_owner`, `scan_leftovers_preview`, and `list_backups`.
- Upgraded `README.md` and added `README.zh-CN.md`, `docs/quick-start.md`, `docs/faq.md`, `docs/faq.zh-CN.md`, and `docs/keyboard.md`.
