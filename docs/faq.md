# Frequently Asked Questions (FAQ)

## Why is unis licensed under AGPL-3.0-only?

unis is a personal, community-driven open-source utility. `AGPL-3.0-only` ensures improvements and derivative tools stay open-source and transparent, matching peer open-source Windows utilities such as Argus and Arke.

## Why did Windows SmartScreen warn about the executable?

Unsigned or freshly signed open-source binaries accumulate SmartScreen reputation gradually. Always download unis exclusively from `https://github.com/MoeexT/unis/releases`, verify `SHA256SUMS.txt` and `gh attestation verify`, and inspect the Authenticode signature once SignPath Foundation signing is active. See [SECURITY.md](../SECURITY.md).

## Does unis run as administrator or install a background service?

**No.** unis starts with regular user privileges, installs zero services and zero kernel drivers, and only requests one-shot UAC elevation for specific allow-listed operations (such as machine-scope uninstallers or HKLM/Program Files cleanup).

## Where are quarantine backups stored, and does self-uninstall delete them?

Backups live under `%LOCALAPPDATA%\unis\backups\`. Each backup contains a SHA-256 verified `manifest.json`, quarantined files, and exported registry snapshots. **Removing unis (`Settings → About → Remove unis` or `unis --uninstall`) intentionally preserves your quarantine backups** so you never lose restore points.

## What are the known limits?

- **No kernel driver / PPL bypass**: unis never bypasses Windows Protected Process Light (PPL) or system-file protections.
- **Dynamic runtime usage**: Static checks cannot detect DLLs loaded dynamically by unregistered portable scripts.
- **No silent auto-cleanup**: Leftover scans never delete anything without explicit review and confirmation.
- **No telemetry**: If you encounter a bug, generate a locally scrubbed report under `Settings → Updates & diagnostics → Report a problem` and review every line before sharing.
