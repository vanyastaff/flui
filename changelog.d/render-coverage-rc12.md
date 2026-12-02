### Added

- `SliverLayoutBuilder` in `flui-view` and `flui-widgets`: a sliver built during layout from its
  `SliverLayoutDimensions` (`new`), which a scroll does not change, or from its whole
  `SliverConstraints` (`of_constraints`), which change on every scroll step. It rebuilds only
  when that value changes or the widget asks, and takes its child's geometry. Its render half is
  `RenderSliverLayoutBuilder` over a `SliverConstraintsCell` in `flui-objects`.
- `SliverFractionalPadding` and `RenderSliverFractionalPadding`: pads a sliver at both main-axis
  ends by a fraction of the viewport's main-axis extent, computed in layout. `try_new` refuses a
  fraction that is negative or not finite with `InvalidSliverPaddingFraction`.
- `PageView::pad_ends`, on by default: a pager whose viewport fraction is below 1 centres its
  first and last page; off, it leaves no blank space at either end.

### Fixed

- An unpadded `PageView` whose pages are narrower than the viewport reports its last page as the
  current one at the end of its range, and a turn back from there moves the pager.
