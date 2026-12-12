### Changed

- **`flui-objects`**: `RenderViewport` and `RenderShrinkWrappingViewport` are repaint boundaries,
  as in Flutter, so a repaint outside a scroll view no longer walks the rows it holds: hovering a
  dashboard sidebar item costs the same over 3 000 table rows as over 300
  ([ADR-0441](/docs/adr/ADR-0441-a-viewport-is-a-repaint-boundary.md)).
