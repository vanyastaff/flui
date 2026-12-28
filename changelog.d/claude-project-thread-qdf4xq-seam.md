### Added

- **`flui-rendering`**: a sliver's layout places a child under a transform.
  `SliverLayoutContext::place_child_under(index, offset, transform)` positions the child at the offset
  and draws it under the matrix about its own origin. Paint, hit testing, semantics, input regions,
  presented nodes, `transform_to` and the inspector's rectangle answer from that one matrix, and a
  child whose matrix alone changed keeps its recording. A value that is not finite is refused with
  `NonFinitePlacement`, and the child is not placed
  ([ADR-0544](/docs/adr/ADR-0544-a-lazy-slivers-layout-places-a-child-under-a-transform-and-a-list-wheel-is-one-such-sliver.md)
  §1, proposed).
- **`flui-rendering`**: `SliverLayoutContext::device_pixel_ratio()`, as the box context has it: a change
  of ratio lays out again the slivers that read it.

### Changed

- **`flui-rendering`**: `ErasedSliverLayoutContext` gained `device_pixel_ratio`, `place_child_under` and
  `unplace_child`, which an implementor answers.

### Removed

- **`flui-rendering`**: `RenderNode::apply_paint_transform`. One node does not know the transform its
  child was placed under; `PipelineOwner::transform_to` and `presented_placement` answer with it.
