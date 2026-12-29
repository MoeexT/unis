# Commits and releases

## Commit messages

Use [Conventional Commits](https://www.conventionalcommits.org/):

```text
<type>(<scope>): <emoji> <description>
```

- `type`: `feat` (new feature), `fix` (bug), `perf` (performance), `refactor`, `docs`, `test`, `build`, `ci`, `chore`.
- `emoji`: `feat` ✨, `fix` 🐛, `perf` ⚡, `refactor` ♻️, `docs` 📝, `test` ✅, `build` 🔧, `ci` 👷, `chore` 🧹; the initial baseline may use `chore: 🎉 ...`.
- `scope`: `core`, `platform`, `app`, `ui`, `cli`, `deps`; omit for cross-module changes.
- The subject line describes the user-visible change in at most 72 characters; the body explains why and impact.
- Breaking changes: add `!` before the colon and a `BREAKING CHANGE: <description>` footer.
- One commit does one kind of thing.

## Change records

User-visible changes add a file under `changes/` (format in [changes/README.md](../changes/README.md)), assembled into `CHANGELOG.md` on release.

Not needed for pure refactors, tests, CI, build scripts, docs, or non-user-facing dependency upgrades.

Entry rules:

- Only describe changes users perceive in the interface or CLI.
- One file covers one thing, uses words users would search for, and avoids internal implementation details and paths.
- Fixes to a feature added in the same cycle merge into that feature's entry describing only the final behavior; "fixes" list only problems that existed in a previous release.
- Breaking changes state what users must do.
- On release, group as Added / Changed / Fixed / Performance / Breaking with Issue links.

## Versioning

- Follow semantic versioning `major.minor.patch`, with optional prerelease suffixes such as `-rc.N`.
- Before 1.0: breaking changes bump minor; `feat` bumps minor; everything else bumps patch.
- Breaking changes are changes users must act on after upgrading: incompatible data formats, incompatible CLI arguments or JSON output, uninstall-entry or elevation-protocol changes, removed features.
- The version is defined in one place only (`Cargo.toml` workspace); `build-release.ps1` reads it by default and the release workflow requires the tag to match it. `-Version` overrides package metadata only for test packages such as the cross-version smoke fixtures.
- Optional: untagged builds may use `+<commit count>.<short hash>` build metadata that does not affect version comparison.

## Release process

1. **Prepare**: review `changes/` and `CHANGELOG.md`; update `docs/scope.md`, `docs/wont-do.md`, `docs/roadmap.md`; check README and screenshots.
2. **Check**: on main run the full check (`cargo xtask check`) and performance budget check; verify install, uninstall, and upgrade in a disposable environment.
3. **Smoke checklist**:
   - Silent install → verify uninstall entry and installed files → silent uninstall → verify uninstall entry and files are gone
   - Overwrite-install from the previous version → settings and backups remain → new version launches
   - Portable build runs directly and writes no registry entries (other than settings/logs)
   - CLI `--json` output and exit codes match the contract
4. **Build**: run `powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1 -Arch x64` and `-Arch arm64` to produce the portable executables, installers, and symbols archives under `dist/`: `unis-<version>-<arch>.exe`, `unis-<version>-<arch>-setup.exe`, `unis-<version>-<arch>-symbols.zip`, `LICENSE`, `SHA256SUMS.txt`, and the channel manifest. Adjust with `-Version`, `-Iscc`, `-OutputDir`, and `-SkipBuild`. `scripts\verify-release.ps1` checks the expected files, every SHA-256 entry, and that the portable executable reports the package version.
5. **Sign**: sign every published channel manifest (`latest.json`, `rc.json`, `nightly.json`) with the offline Minisign release key that matches `OFFICIAL_MINISIGN_PUBLIC_KEY` in `crates/core/src/updater.rs`, and upload the detached `<manifest>.minisig` next to it. `build-release.ps1` and `release.yml` currently produce and upload only the unsigned manifest: the in-app updater rejects unsigned manifests by design, so a newer stable release without a valid `.minisig` is reported as an error instead of being offered. Wire manifest signing into the pipeline before relying on in-app updates for a release. An Authenticode certificate is optional to reduce SmartScreen and antivirus false positives.
6. **Publish**: push a `vX.Y.Z` tag → `.github/workflows/release.yml` verifies the tag matches the `Cargo.toml` version → runs the full checks (fmt, typos, clippy, tests, audit, deny) → installs the pinned Inno Setup 6.7.4 compiler → builds and verifies x64 and ARM64 artifacts, running the performance budget check and silent install/upgrade/uninstall smoke on x64 → generates release notes from the matching `CHANGELOG.md` section → uploads the package artifacts. The publish job then merges both architectures, writes the combined `SHA256SUMS.txt` and unsigned channel manifest, attests build provenance, and creates the GitHub Release with both portable executables, both installers, symbols archives, `LICENSE`, `SHA256SUMS.txt`, release notes, manifest, and verification instructions.
7. **After release**: optionally submit to VirusTotal and link results in the release notes; submit a WinGet manifest when available.

## Installer

Use Inno Setup 6.7.4 or later (built-in wizard and localization, dark mode since 6.7, Pascal `[Code]` for atomic replace/rollback, already validated in Arke).

- Default per-user install to `%LOCALAPPDATA%\Programs\unis` without elevation; the dialog offers an all-users option (`PrivilegesRequired=lowest` + `PrivilegesRequiredOverridesAllowed=dialog`).
- The installer writes only: program files, optional Start Menu shortcut, and `HKCU\...\Uninstall\{2FB128EA-E184-42FA-B787-C5F180EC001A}_is1` (HKLM for all-users installs).
- Silent install: `unis-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART`; add `/NOREDIRECTIONGUARD` for updates (Arke's RedirectionGuard handling) and `/LAUNCH` when needed.
- Uninstall: Inno runs `unis.exe --uninstall --quiet` via `[UninstallRun]` before deleting program files to clean that user's settings, cache, logs, and IPC while keeping quarantine backups, then removes program files, shortcuts, and the uninstall entry; silent switches are `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART`. `--quiet` prompts nothing and does not launch Inno; when the user runs `unis --uninstall` directly, the installed build confirms and launches its sibling `unins000.exe`, while the portable build only cleans owned data and tells the user to delete the exe.
- Overwrite upgrades do not run the old uninstaller; settings and backups live outside the install directory and survive upgrades; the installer updates the uninstall entry.
- In a disposable environment or CI, run `scripts\smoke-install.ps1` (requires `UNIS_DISPOSABLE_MACHINE=1`) to verify silent install, settings/backup preservation across upgrades, silent uninstall cleaning data while keeping backups, and the portable build writing no uninstall entry; `.github/workflows/smoke.yml` runs the same flow manually or nightly.
- Installer and uninstaller support SHA-256; once update signing is enabled, provide minisign checksum files too.
- Not NSIS: Tauri templates exist, but UI and dark mode need more manual scripting; Inno's built-ins need less maintenance.

## Release channels

- **nightly/manual**: manually triggered, builds and uploads the package artifact without publishing, for machine verification.
- **rc**: release candidates before stable, for upgrade and compatibility verification.
- **stable**: official releases.

Maintain only stable for now; add nightly/rc once automatic updates land. Run `release.yml` with `workflow_dispatch` to exercise the package job without creating a GitHub Release; only a `v*` tag runs the publish job, and only that job has `contents: write`.

## Pre-release checklist

- [ ] Every user-visible change has a `changes/` entry and is assembled
- [ ] Breaking changes are marked and state required user action
- [ ] `docs/` behavior descriptions match the implementation; `docs/design.md` is in sync
- [ ] Full checks pass
- [ ] Performance budget check passes (`perf` workflow, or run the perf tool locally then `scripts\check-perf.ps1`)
- [ ] Disposable environment completes install/uninstall/upgrade smoke
- [ ] Version matches the tag
- [ ] Release notes, SHA-256, and the channel manifest plus detached `.minisig` are complete and signed with the pinned release key

## License and third-party notices

- Update third-party license notices on dependency changes (later generated with `cargo-about` and embedded in the About page).
- The project uses AGPL-3.0-only; release artifacts include the full license text and project `LICENSE`.
- Reused Argus/Arke AGPL code keeps original copyright and license notices with provenance; Arke code also follows its `NOTICE` attribution, provenance, and name terms.
