### Fixed

- **`flui-objects`**: a `Row` or `Column` with one child under `MainAxisAlignment::SpaceBetween` puts it
  at the edge the axis begins from, as `Wrap` does. Under RTL, or `VerticalDirection::Up`, the child
  stood at the opposite edge.
- **`flui-objects`**: a `Wrap` asked for its intrinsic cross extent measures a child no larger than the
  wrap lays it out. Inside `IntrinsicHeight` or a `Grid` row, a `Wrap` holding a text wider than itself
  got the height of one line, and the other lines were drawn over what stood below.
