---
type: feat
scope: cli
summary_en: Add cryptographically verified in-app/CLI updater, ARM64 multi-arch release pipeline, SignPath Foundation signing & provenance, WinGet/Scoop manifests, multilingual Inno Setup installer, SECURITY/PRIVACY policies, and zh-TW i18n
summary_zh: 新增带 Minisign 验签与防降级机制的应用内/CLI 更新器、ARM64 多架构发布流水线、SignPath 开源代码签名与构建溯源、WinGet/Scoop 清单、多语言 Inno Setup 安装包、安全隐私政策与繁体中文 (zh-TW) 语言支持
---

- Added `unis_core::updater`, `unis_platform::updater`, and `unis_app::updater` supporting SemVer ordering, Minisign Ed25519 signature verification via `ring`, trusted-comment anti-downgrade version & channel binding, signed release-notes digest checks, optional ML-DSA dual-signature hook, native WinHTTP HTTPS transport with mirror/proxy support, and atomic executable replacement with automatic launch-check rollback.
- Added CLI `unis update [--check] [--channel stable|rc|nightly] [--mirror-or-proxy ...] [--json]` and Settings → Updates & diagnostics **Check now** workflow.
- Added Traditional Chinese (`locales/zh-TW.json` / `Locale::ZhTw`), count-aware `Strings::plural`, and automated key + `{placeholder}` parity tests across `en`, `zh-CN`, and `zh-TW`.
- Extended `scripts/build-release.ps1`, `scripts/verify-release.ps1`, `installer/unis.iss`, and `.github/workflows/release.yml` for x64 + ARM64 builds, versionless `latest` aliases, channel manifest emission, `.pdb` symbols, GitHub Artifact Attestations, SignPath Foundation signing, VirusTotal submission (`.github/workflows/virustotal.yml`), WinGet (`scripts/generate-winget.ps1`, `.github/workflows/winget.yml`), Scoop (`packaging/scoop/unis.json`), `SECURITY.md`, and `PRIVACY.md`.
