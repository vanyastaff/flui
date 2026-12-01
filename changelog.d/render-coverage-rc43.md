### Changed

- `RenderSliverList`, `RenderSliverFixedExtentList` and `RenderSliverGrid` report the children
  their last layout showed as the layout fact `shown` (`SnapshotNode::fact`), which replaces the
  fact `attached_child_count`; `RenderSliverCarousel`'s `shown` no longer counts an item whose
  mask is empty.

### Fixed

- After a layout that returns an error or panics, `RenderSliverList`,
  `RenderSliverFixedExtentList`, `RenderSliverGrid` and `RenderSliverCarousel` hit no child, and
  the next semantics pass publishes none, until a layout succeeds; they used to hit the children
  of their last good layout.
