### Added

- **`flui-view`**: `ViewValue`, the value comparison of a view's field, with `#[derive(ViewValue)]`
  for a struct or enum of data. Primitives, strings, `Duration`, slices, `Vec`, `Option`, tuples,
  `ValueKey` and `Signal` compare by value or slot; `Rc` and `Arc` compare by pointer.

### Changed

- **`flui-view`**: a derived view that is not `PartialEq` now skips the rebuild of an equal view,
  comparing its fields one by one through `ViewValue` or `Copy + PartialEq` (ADR-0448). A view
  with a field nothing can compare (a callback, a shared cell, a child view) is still rebuilt. A
  view whose `build` reads state outside its fields and framework-tracked sources is marked
  `#[view(always_rebuild)]`.
