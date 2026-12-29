### Added

- **`flui-objects`**: `RenderSliverWheel`, a list wheel as one sliver of an ordinary viewport, and its
  arithmetic, `WheelGeometry`. Its items stand round a cylinder with Flutter's diameter ratio,
  perspective, squeeze, off-axis fraction and magnifier, along any axis. An item is hit, published and
  reported where it is drawn, before the first paint too; one frame lays out the items in sight
  whatever the count; the magnified item is drawn once
  ([ADR-0544](/docs/adr/ADR-0544-a-lazy-slivers-layout-places-a-child-under-a-transform-and-a-list-wheel-is-one-such-sliver.md)
  §2).
- **`flui-view`**: `SliverWheel`, the wheel with items built on demand.
