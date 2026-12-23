### Changed

- **`flui-objects`**: `RenderViewport` and `RenderShrinkWrappingViewport` are repaint boundaries,
  as in Flutter, so a repaint outside a scroll view no longer walks the rows it holds: hovering a
  dashboard sidebar item costs the same over 3 000 table rows as over 300
  ([ADR-0441](/docs/adr/ADR-0441-a-viewport-is-a-repaint-boundary.md)).
- **`flui-rendering`**: a paint leaves out a row that a clip hides even when the row holds a repaint
  boundary, such as a nested scroll view, once the row lies farther from the clip than a viewport's
  250-unit cache extent; a scroll over 200 rows that each hold a viewport paints 507 render objects
  where it painted 2 003
  ([ADR-0490 §6](/docs/adr/ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md)).
