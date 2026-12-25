# changes/

Write one file for every **user-visible** change when implementing it; release notes are assembled from these into `CHANGELOG.md`.

No entry is needed for pure refactors, tests, CI, build scripts, documentation, or dependency upgrades (unless they affect users).

## Format

File name: `<unix timestamp>-<kebab-case slug>.md`, for example `1797999999-quiet-msi-uninstall.md`.

```md
---
kind: feature
area: uninstall
issues: [12]
---

Silent MSI uninstalls now call msiexec directly and no longer show an interactive window.
```

- `kind`: one of `feature`, `fix`, `perf`, `breaking`.
- `area`: one of `inventory`, `uninstall`, `leftover`, `backup`, `cli`, `ui`, `build`.
- `issues`: related Issue numbers, optional; not part of the user-visible text.
- Body: one or two plain sentences a user can understand, using words users would search for, without internal implementation details or file paths.
- One file covers one thing; follow-up fixes to the same feature are merged into the original entry and describe only the final behavior.
