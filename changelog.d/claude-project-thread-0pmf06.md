### Fixed

- **`flui-objects`**: a `RenderPhysicalModel` or `RenderPhysicalShape` with no child casts its
  shadow and paints its fill over the size its constraints give it, so a sized `PhysicalModel`
  or `PhysicalShape` without a child shows its surface instead of nothing. At zero size it still
  draws nothing.
