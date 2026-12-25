---
kind: fix
area: ui
---

Dragging the divider between two installed-list columns now resizes both adjacent columns together while the pointer is still down, so the boundary follows it and the columns visibly trade width instead of only the left column changing. The Size column stays left-aligned like the rest of the list, so widening it reveals space on the right of its text instead of dragging the text along with the divider. The divider stops when either adjacent column reaches its minimum or maximum instead of continuing to grow the left column into unused window space, and unrelated columns stay in place across interface languages and display scaling.
