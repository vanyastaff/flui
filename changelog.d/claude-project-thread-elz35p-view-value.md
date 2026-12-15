### Added

- **`flui-view`**: `ViewValue`, the value comparison of a view's field, with `#[derive(ViewValue)]`
  for a struct or enum of data. Primitives, strings, `Duration`, `Color`, `Alignment`, the
  geometry values (`Offset`, `Size`, `Rect`, `EdgeInsets`, …), slices, `Vec`, `Option`, tuples
  and `ValueKey` compare by value, `Signal` by its slot, and an `Rc` or `Arc` of a `ViewValue` by
  pointer.

### Changed

- **`flui-view`**: a derived view that is not `PartialEq` now skips the rebuild of an equal view,
  comparing its fields one by one through `ViewValue` (ADR-0448). A view with a field nothing
  can compare (a callback, a shared cell, a child view, a type that does not derive
  `ViewValue`) is still rebuilt. A view whose `build` reads state outside its fields and
  framework-tracked sources is marked `#[view(always_rebuild)]`.
