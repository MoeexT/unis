# unis Quick Start Guide

## 1. Install or Run Portable

- **Installer (recommended)**: Run `unis-<version>-x64-setup.exe` (or `arm64`). By default it installs into `%LOCALAPPDATA%\Programs\unis` with no UAC prompt and optionally adds `unis` to your user `PATH`.
- **Portable**: Copy `unis-<version>-x64.exe` anywhere and launch it directly.

## 2. Everyday Uninstall Workflow

1. Browse or search (**Ctrl+F**) your applications on the **Software** tab, or narrow with quick filter chips (`Large`, `Recent`, `MSI`, `EXE`, `Current user`, `All users`).
2. Select an app to view its Authenticode signature status, install location, disk footprint breakdown, and related install-cohort apps in the right details pane.
3. Press **Delete** or click **Uninstall…** (or right-click → **Add to batch uninstall queue** to queue multiple apps sequentially).
4. After the vendor uninstaller finishes, unis automatically runs a read-only before/after leftover scan (configurable in **Settings → Uninstall & cleanup**).
5. Review grouped candidates (**Safe to clean**, **Needs review**, **Protected**). Semantic hints label likely user data/saves separately from caches and logs.
6. Click **Clean selected**. By default, selected files and registry keys are moved into quarantine (`%LOCALAPPDATA%\unis\backups\`) before removal so you can restore any item later from **History** or **Backups**.

## 3. Identify Unknown Popups or Shortcuts

- Press **Ctrl+L** (or click **Locate**) to pick any desktop window/popup with a crosshair, drop a `.lnk` shortcut or `.exe` file, or paste a path.
- unis identifies the owning app (or lets you review orphan leftovers) without modifying the window.

## 4. Unlocking High-Risk Operations (Optional)

All high-risk actions are **off by default**. To enable uninstalling system components, reviewing non-allow-listed custom folders, terminating locking processes, or removing Store/MSIX packages in-app, open **Settings → Safety & advanced**. Structural OS roots (`C:\`, `Windows`, `System32`, `Program Files` root, user profile roots, and junctions/symlinks) remain unconditionally blocked.

## 5. Using the CLI & Read-Only MCP

```powershell
unis list --json
unis info "Contoso Studio" --footprint --json
unis scan --global --dry-run
unis update --check --json
unis mcp   # on-demand read-only stdio MCP server for local AI tools
```
