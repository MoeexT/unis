# AGENTS.md

Rules and lessons for AI agents (Codex, etc.) working in this repository. Human-facing documentation lives in `README.md` and `docs/`; this file holds only always-applicable rules and "what changed → what to validate".

## Read first

- Scope and trade-offs: `docs/scope.md`, `docs/wont-do.md`, `docs/roadmap.md`
- Architecture and boundaries: `docs/architecture.md`
- For deletion, backup, and elevation changes: read `docs/safety.md` first
- For interface changes: read `docs/design.md` first
- Build, test, environment: `docs/development.md`
- Commits, change records, releases: `docs/releasing.md`, `changes/README.md`
- Reference projects: `docs/references.md`

`refs/` contains read-only reference clones of Argus and Arke, ignored by `.gitignore`. unis shares AGPL-3.0 with them, so code reuse is license-compatible, but prefer independent implementation. If reusing, preserve original copyright and license notices and record provenance; reusing Arke code also requires following its `NOTICE` attribution, provenance, and name terms.

## Project

- unis is a Windows uninstall utility: Rust + `windows` crate directly calling Win32, GPUI interface, no WebView.
- Target systems: Windows 10 1809+ and Windows 11; x64 first, ARM64 later.
- Positioning: personal tool, open source; scope covers only list, uninstall, leftover scan, backup/restore, and CLI.
- The main process runs with regular privileges; only specific operations elevate.

## Hard constraints

- **Tests never touch the real system**: unit and integration tests use in-memory fakes, `tempfile`, and sandbox roots (`UNIS_SANDBOX_ROOT`). Tests needing real registry/filesystem access are marked `#[ignore]`, registered in the machine-test list in `docs/development.md`, and run only on disposable machines or CI with `UNIS_DISPOSABLE_MACHINE=1`.
- **Deletion safety**: delete only user-confirmed paths; default cleanup stays under allow-listed roots, while planned high-risk removals (non-allow-listed custom paths or system components) require explicit opt-in, prominent danger warnings, and explicit confirmation; back up to quarantine before deleting by default; do not follow junctions/symlinks; never delete drive roots, Windows, System32, or user-profile roots. Write tests covering boundaries and rejection paths.
- **Elevation boundary**: never stay resident as administrator; never install services or drivers. Elevation runs only through a one-shot `runas` helper executing allow-listed operations; the helper validates arguments and never runs arbitrary commands.
- **Thread boundary**: the UI thread does no registry, filesystem, process, network, or MSI calls; `render` only draws; OS calls live in `unis-platform`; pure logic lives in `unis-core`.
- **Data safety**: no telemetry; logs never contain credentials, account names, real user directories, or file contents; repositories, tests, and screenshots contain no personal local machine info; test data uses fictional values (such as Contoso).
- **Stay in scope**: do not change global Rust toolchain, linker, or `RUSTFLAGS`; do not overwrite others' uncommitted changes; never push, tag, or release without explicit request.
- **Reuse compliance**: see `refs/` above; never use Arke's name or logo for this project.
- **Build environment**: build, test, and run the GUI on Windows with the MSVC toolchain; WSL2 is only for editing, scripts, and docs.

## Validation scope and frequency

Choose the minimal sufficient validation based on actual impact; run checks in one batch once the batch settles.

| Change | Default validation |
| --- | --- |
| Docs, comments, `docs/` | Check facts, links, and diff; no build |
| `unis-core` logic | `cargo fmt --all --check`, `cargo clippy -p unis-core --all-targets -- -D warnings`, `cargo test -p unis-core` |
| `unis-platform` | fmt/clippy/test for the crate + sandbox integration tests; run registered machine tests for real-system behavior |
| `unis-app` | fmt/clippy/test for relevant crates; sandbox tests for task/elevation/uninstall flows |
| `unis-ui` | Tests for the crate + corresponding GPUI step files/screenshots; verify 100–200% scale and Chinese/English |
| `unis-cli`, argument parsing, JSON output | CLI contract tests (arguments, output schema, exit codes) |
| Dependencies, toolchain, build scripts | `cargo fmt/clippy/test`, `cargo audit`, `cargo deny check`, `cargo shear`; update third-party notices |
| CI, release scripts | Run the corresponding scripts locally; check the release flow against the `docs/releasing.md` checklist |

- The full check (`cargo xtask check`, once it exists) runs only for major public-interface, data-format, dependency, or build-chain changes, and before release.
- After validation passes, state in the reply what ran, what did not, and why; do not put validation notes in the commit body.

## Commits and change records

- Use Conventional Commits with emoji: `<type>(<scope>): <emoji> <description>`. `type` uses `feat` (✨), `fix` (🐛), `perf` (⚡), `refactor` (♻️), `docs` (📝), `test` (✅), `build` (🔧), `ci` (👷), `chore` (🧹); the initial baseline may use `chore: 🎉 ...`. `scope` uses `core`, `platform`, `app`, `ui`, `cli`, `deps`; omit for cross-module changes.
- The first line describes a user-understandable change; the body explains why and impact; breaking changes add `!` and `BREAKING CHANGE:`.
- One commit does one kind of thing. Features, incidental refactors, and docs are separate commits.
- User-visible changes add an entry under `changes/` (format in `changes/README.md`); behavior changes update `docs/`; design changes update `docs/design.md`.

## Conventions

- Communicate with the user in the user's language; code, comments, logs, and test names are in English; interface copy is centralized in `locales/`.
- Code comments explain why, not what. Each `unsafe` block does one operation and writes `// SAFETY:`.
- No new `mod.rs`; locks use `parking_lot`; never commit `todo!`, `dbg!`, or debug `println!`.
- Update user documentation and `changes/` together with behavior changes; do not wait until release.
- Before adding a dependency, confirm it builds on Windows 10 1809+, x64 and ARM64; prefer pure Rust and AGPL-compatible permissive licenses (MIT/Apache-2.0/BSD).
