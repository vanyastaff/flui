### Added

- `PipelineCell::note_layout_marks` answers whether the last pass left a layout mark on a node that a frame driver has not seen marked yet.

### Fixed

- A render object that asks another for a layout while it is laid out has it in the same frame before the last build, so a `LayoutBuilder` below no longer paints what it built for the old constraints. A node asked for a second time with nothing built in between waits for the frame's own layout.
