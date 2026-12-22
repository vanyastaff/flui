### Added

- **`flui-objects`**: `RenderSingleChildViewport`, the viewport over one box: it lays the box out
  unbounded along the scroll axis and takes its size within the parent's constraints.

### Changed

- **`flui-widgets`**: a `SingleChildScrollView` is as large as its child, as far as its parent
  allows, on both axes. Under loose constraints (a `Scaffold`'s body, a `CupertinoPageScaffold`'s
  child, a `Stack`) it no longer fills the room its parent offers: give it a `SizedBox`, an
  `Expanded` or a `SizedBox::expand` where the whole room should scroll whatever the content's size.
- **`flui-widgets`**: a `RefreshIndicator` hands its content the constraints it was given, and a
  `CollapsingHeader` stretches its body across the scroll, so a pull or a drag that starts beside
  content smaller than the window still reaches them.

### Fixed

- **`flui-widgets`**: a `SingleChildScrollView` whose parent leaves an axis unbounded shows its
  content. As the row of a `ListView::builder`, the child of a `Column` or the item of a horizontal
  list it was refused its layout and showed nothing, unless a box of a fixed size held it.
- **`flui-widgets`**: revealing a row of a shrink-wrapped list inside another list no longer scrolls
  the outer list by the height of the inner one's sticky header.
- **`flui-rendering`**, **`flui-widgets`**: a scroll view whose controller is seeded with a NaN
  (`ScrollController::with_initial_scroll_offset`, `ScrollPosition::fixed` and `with_writer`) starts
  at zero. The NaN used to outlive every layout, and the content was placed nowhere.
