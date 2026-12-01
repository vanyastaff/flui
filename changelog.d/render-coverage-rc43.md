### Changed

- `RenderSliverList`, `RenderSliverFixedExtentList` and `RenderSliverGrid` describe the children
  their last layout showed as the inspection field `shown`, which replaces
  `attached_child_count`.

### Fixed

- After a layout that returns an error or panics, `RenderSliverList`,
  `RenderSliverFixedExtentList`, `RenderSliverGrid` and `RenderSliverCarousel` hit no child, and
  the next semantics pass publishes none, until a layout succeeds; the lists and the grid used to
  hit the children of their last good layout.
