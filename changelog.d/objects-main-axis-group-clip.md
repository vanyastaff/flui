### Fixed

- `flui-objects`: `RenderSliverMainAxisGroup` implements `describe_approximate_paint_clip` for children overlapped by a preceding pinned or returning floating header, so semantics and input regions clip covered slivers to the header's trailing edge.
