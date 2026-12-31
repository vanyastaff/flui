### Added

- **`flui-layer`**: `CrossingLayer::over_its_parts` is the box over what shows of a plane in parts.

### Changed

- **`flui-engine`**: a plane of a `Space3d` that crosses others under a camera is drawn once, however many
  parts of it show. Six that cross take half the render passes they took
  ([ADR-0591](/docs/adr/ADR-0591-planes-that-share-a-space-are-children-of-one-box-which-orders-them-by-depth.md)).

### Fixed

- **`flui-layer`**: a change on a plane one of whose parts is not cut damages all of the plane. It damaged what
  the parts that are cut leave.
