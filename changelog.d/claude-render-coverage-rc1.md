### Added

- **`flui-objects`**: `RenderAnimatedInset::has_visual_overflow()`, as on the other boxes that clip
  at their overflow.

### Changed

- **`flui-objects`**: `has_visual_overflow()` on `RenderStack`, `RenderIndexedStack`,
  `RenderWrap`, `RenderFittedBox`, `RenderAnimatedSize`, `RenderConstraintsTransformBox` and
  `RenderAnimatedInset` is `true` before the first layout, after a layout that returned an error or
  panicked, after a layout in which a descendant failed and handed the box a stand-in size, and
  after a layout whose size the pipeline refused: the box clips to its size until it lays out again
  in a pass that succeeds. `RenderIndexedStack` answers for its displayed child only, so neither a
  hidden child that overflows nor one whose layout fails makes it clip.
- **`flui-objects`**: `RenderStack` and `RenderIndexedStack` clip a non-positioned child that an
  alignment beyond -1..=1 carries outside them, as they clip a positioned child placed past an
  edge.
- **`flui-objects`**: `RenderFittedBox::set_fit` reports a relayout, because whether the box
  crops is decided in layout; `RenderWrap::set_clip_behavior` and
  `RenderAnimatedSize::set_clip_behavior` also report a semantics update.
- **`flui-testing`**: `LaidOut::has_visual_overflow` reads every box that clips at its overflow,
  not only `RenderFittedBox` and `RenderConstraintsTransformBox`.

### Fixed

- **`flui-objects`**: a child that `RenderStack`, `RenderIndexedStack`, `RenderWrap`,
  `RenderFittedBox`, `RenderAnimatedSize` or `RenderConstraintsTransformBox` clips at its overflow
  now has its semantics rectangle and its input regions cut where its paint is cut, as under a
  `RenderClipRect`; a child wholly outside such a box reports no input region
  ([mapping decisions](/crates/flui-objects/ARCHITECTURE.md)).
- **`flui-objects`**: on a side shorter than 2^19 px, a child that fits exactly against a box's far
  or near edge, and a covering fit of a child with the box's own aspect ratio, no longer read as
  overflowing by a rounding error and push a clip that cuts nothing.
- **`flui-objects`**: `RenderAnimatedSize` clips when its aligned child lies outside it, including
  after a resize its motion refused, and under tight constraints it aligns its child in the box
  instead of leaving it at an offset kept from an earlier, larger child. Under tight constraints it
  serves the baseline of the child it laid out, and none once the child is gone.
