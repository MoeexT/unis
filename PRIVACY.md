# Privacy Policy

**unis collects zero telemetry, zero analytics, and zero crash uploads.**

## What Stays Strictly Local on Your PC

| Location | Purpose | Removable via Self-Uninstall? |
| --- | --- | --- |
| `%APPDATA%\unis\settings.json` | Interface, appearance, safety opt-ins, and exclusion preferences | Yes |
| `%LOCALAPPDATA%\unis\history.json` | Local uninstall, cleanup, and restore receipt timeline | Yes |
| `%LOCALAPPDATA%\unis\icons\` | Content-addressed decoded application icon cache | Yes |
| `%LOCALAPPDATA%\unis\logs\` | Bounded (512 KiB × 3) rotated local logs with usernames, computer names, and profile paths scrubbed before writing | Yes |
| `%LOCALAPPDATA%\unis\backups\` | Quarantine backups created before leftover deletion | **Preserved** so you never lose restore points |

## Diagnostic Reports

When you click **Generate report** under `Settings → Updates & diagnostics`, unis composes a local Markdown summary with usernames, computer names, and user profile paths masked by default. Nothing is sent anywhere unless you manually copy or attach it to a GitHub Issue.

## Network Requests

- **Default**: unis makes **no** network requests during inventory listing, uninstalling, leftover scanning, backup, or restore.
- **Update checks**: Optional checks contact `https://github.com/MoeexT/unis/releases` (or your configured HTTPS mirror / HTTP proxy) over TLS via native Windows WinHTTP to fetch signed release metadata only. You can disable automatic update checks at any time in `Settings → Updates & diagnostics`.
