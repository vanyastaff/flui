### Added

- **`flui-objects`**: `RenderSingleChildViewport`, the viewport over one box: it lays the box out
  unbounded along the scroll axis and takes its size within the parent's constraints.

### Changed

- **`flui-widgets`**: a `SingleChildScrollView` is as large as its child, as far as its parent
  allows, on both axes. Under loose constraints it no longer fills the room its parent offers: give
  it a `SizedBox`, an `Expanded` or a `SizedBox::expand` where the whole room should scroll whatever the
  content's size.

### Fixed

- **`flui-widgets`**: a `SingleChildScrollView` whose parent leaves an axis unbounded shows its
  content. As the row of a `ListView::builder`, the child of a `Column` or the item of a horizontal
  list it was refused its layout and showed nothing, unless a box of a fixed size held it.
