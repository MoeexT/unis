# Security Policy

## Reporting a Vulnerability

Please report security issues (especially privilege-escalation, elevation-helper boundary bypasses, reparse-point/symlink deletion bugs, or update-verification flaws) **privately** rather than opening a public GitHub issue:

- Use GitHub **Private Vulnerability Reporting** on [github.com/MoeexT/unis/security/advisories](https://github.com/MoeexT/unis/security/advisories).
- Include reproduction steps, Windows version, and whether the issue requires administrator rights.
- We aim to acknowledge reports within 72 hours and publish coordinated fixes with credit (unless you prefer anonymity).

## Official Downloads & Anti-Impersonation

The **only** official binary distribution for unis is:

- GitHub Releases: `https://github.com/MoeexT/unis/releases`
- Official WinGet package (`MoeexT.unis`) and Scoop manifest (`packaging/scoop/unis.json`) pointing directly to GitHub Releases.

We do **not** distribute unis through third-party download portals, ad-bundled wrappers, or paid websites. unis **never** requests administrator rights at startup.

### How to Verify Downloads

1. **SHA-256 checksum**:
   ```powershell
   Get-FileHash .\unis-<version>-x64.exe -Algorithm SHA256
   ```
   Compare the output against `SHA256SUMS.txt` attached to the GitHub Release.
2. **GitHub Artifact Attestation**:
   ```powershell
   gh attestation verify .\unis-<version>-x64.exe -R MoeexT/unis
   ```
3. **Authenticode signature (when SignPath signing is enabled)**:
   ```powershell
   Get-AuthenticodeSignature .\unis-<version>-x64.exe
   ```
4. **In-app update verification**:
   `unis` verifies channel manifests (`latest.json` / `rc.json` / `nightly.json`) using pinned **Minisign (Ed25519)** keys with trusted-comment version and channel binding (anti-downgrade), verifies signed release-notes digests, enforces HTTPS, and verifies SHA-256 hashes before performing an atomic executable swap with automatic launch-check rollback.

## Free Open-Source Code Signing Policy

Free code signing is provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/) (once enrolled).

- **Committers and reviewers**: Project maintainers of `MoeexT/unis`.
- **Approvers**: Designated release maintainers reviewing tagged builds generated exclusively by GitHub Actions (`.github/workflows/release.yml`).
- **Privacy & data**: This program does not transfer any information to other networked systems unless specifically requested by the user (e.g., opt-in/configurable update checks). See [PRIVACY.md](PRIVACY.md).
