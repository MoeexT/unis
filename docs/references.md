# Reference projects and trade-offs

Local read-only reference clones live in `refs/Argus` ([Ray-lea/Argus](https://github.com/Ray-lea/Argus)) and `refs/Arke` ([Koimsurai/Arke](https://github.com/Koimsurai/Arke)); both are ignored by `.gitignore`. This project shares AGPL-3.0 with them, so code reuse is license-compatible, but we still prefer learning from their approaches and public APIs and implementing independently. Reuse requires preserving notices and following Arke's `NOTICE` terms.

## Practices adopted

| Practice | Source | Where it lands in unis |
| --- | --- | --- |
| Rust + `windows` crate + GPUI, single-exe native app | Argus / Arke | [architecture.md](architecture.md) |
| Per-directory `AGENTS.md`, validation levels, and "what changed → what to check" | Argus | [AGENTS.md](../AGENTS.md), [development.md](development.md) |
| Source checks as policy (theme tokens, copy, layer boundaries) | Arke | Future `unis-ui` tests and `unis-platform` boundary checks |
| Map changes to checks by file (`verify`) | Argus | Future `cargo xtask verify` |
| UI step files: action sequence → assertions and screenshots | Argus | Future `tools/unis-probe/steps/` |
| Performance baselines and budgets (exe size budget evaluated later) | Arke | `.github/perf/`, `perf.yml` |
| Disposable-environment install/uninstall/upgrade smoke | Argus | Future nightly/manual workflow |
| Sandbox root for tests, never touching real user files | Arke | `UNIS_SANDBOX_ROOT`, `UNIS_DISPOSABLE_MACHINE` |
| "System changes contract" documentation | Arke `docs/system-changes.md` | [safety.md](safety.md) |
| changesets: one user-readable sentence plus metadata | Arke | [changes/README.md](../changes/README.md) |
| Issues only for a solo project to keep code quality controllable | Arke | [CONTRIBUTING.md](../CONTRIBUTING.md) |
| Save GPUI patches as patch files and verify automatically | Arke / Argus | [development.md](development.md#gpui-and-upstream) |
| No resident privileged service; elevate per operation | Argus's privileged-service complexity as a counterexample | [safety.md](safety.md) |
| AGPL-3.0-only license | Argus / Arke | [LICENSE](../LICENSE) |
| Inno Setup 6.7.4+ installer and silent uninstall flow | Arke | [releasing.md](releasing.md#installer) |

## Explicitly not copied

- **OpenSpec / separate PRD**: use `docs/` + `changes/` + executable scenarios; rationale in [wont-do.md](wont-do.md).
- **Resident LocalSystem service and driver**: Argus built one for its task manager; the cost and attack surface do not fit an uninstall utility.
- **15+ CI workflows and a multi-language documentation matrix**: keep only essential checks at this stage and add more once the community grows.
- **Plugin system, Install Tracker, multi-user auditing**: not in scope for now.
- **Extensive UI/hardware-specific code**: unis targets uninstall scenarios and does not chase feature count.

## Reference entry points

- Argus: `refs/Argus/AGENTS.md`, `refs/Argus/docs/development/release.md`, `refs/Argus/docs/not-planned.md`, `refs/Argus/tools/window-probe/`, `refs/Argus/scripts/lib/verify.mjs`
- Arke: `refs/Arke/CONTRIBUTING.md`, `refs/Arke/docs/design.md`, `refs/Arke/docs/system-changes.md`, `refs/Arke/.changeset/README.md`, `refs/Arke/.github/workflows/`
