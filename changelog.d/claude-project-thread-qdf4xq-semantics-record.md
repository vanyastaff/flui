### Added

- **`flui-semantics`**: the description of a node (`Inspect`) holds everything its configuration
  publishes: its relations and anchors, its collection, table shape and cell, set size, sort
  direction, numeric range, scroll direction, text runs and selections, hosted runs and focus node.

### Changed

- **`flui-semantics`**: the description of a node names a native view as `NativeView#n`, numbered in
  the order the walk meets it, where it printed the id its owner minted; its fields come in another
  order.
