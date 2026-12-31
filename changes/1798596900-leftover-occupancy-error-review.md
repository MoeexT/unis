---
kind: fix
area: leftover
---

When some selected leftovers are in use or their occupancy cannot be verified, cleanup now skips only those items and continues cleaning the rest instead of failing the whole batch. The result reports how many items were cleaned and skipped, and the retained review marks each skipped item with its occupying process or the reason occupancy could not be verified; if every selected item is blocked, nothing is changed and the review stays available for adjustment.
