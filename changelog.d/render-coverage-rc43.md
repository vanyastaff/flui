### Changed

- `RenderSliverList`, `RenderSliverFixedExtentList` and `RenderSliverGrid` report the children
  their last layout showed as the layout fact `shown` (`SnapshotNode::fact`), which replaces the
  fact `attached_child_count`.
- `RenderSliverList`, `RenderSliverFixedExtentList` and `RenderSliverGrid` paint, hit and publish
  (`visits_child_for_semantics`) only the children their last layout showed, and publish a pinned
  child without painting or hitting it; they used to paint and hit every attached child but a
  pinned one and to answer `true` for every child.

### Fixed

- After their own layout returns an error or panics, `RenderSliverList`,
  `RenderSliverFixedExtentList`, `RenderSliverGrid` and `RenderSliverCarousel` hit no child, and
  the next semantics pass publishes none, until a layout succeeds; they used to hit the children
  of their last good layout. After a panic they paint none either: a later pass that skips the
  poisoned sliver keeps the extent it last committed as a blank band.
