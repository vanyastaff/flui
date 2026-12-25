### Added

- `PipelineCell::layout_is_pending` applies the marks accepted since the last pass and answers whether a layout waits for one.

### Fixed

- A render object that asks another for a layout while it is laid out has it in the same frame before the last build, so a `LayoutBuilder` below no longer paints what it built for the old constraints. Render objects that ask each other without end stop the frame after ten passes, with one error in the log.
