### Added

- **`examples`**: `gui_bench`, the workbench app of the gui-bench suite, and `gui_bench_profile`,
  which times its interactions headless.
- **`flui-layer`**: `ContentBuilder::mark` and `ContentBuilder::truncate` return a content being
  built to an earlier place.

### Changed

- **`flui-rendering`**: a paint leaves out of the scene the children a clip of their parent's
  fragment hides, and does not walk the clean ones (ADR-0411). A hover over one row of a
  scrolled 3 000-row column repaints in 0.9 ms where it took 37 ms.
- **`flui-view`**: a view that derives `StatelessView` or `StatefulView` and is `PartialEq` is
  not built again when its parent offers an equal view (ADR-0412). A view type that implemented
  `PartialEq` for another purpose and relied on being rebuilt by its parent each time now
  rebuilds only when it compares unequal or something it reads changes.
