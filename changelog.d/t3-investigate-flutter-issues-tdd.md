### Added

- **`flui-animation`**: `MotionSpec::is_immediate` reports whether a curve segment is shorter than one millisecond and settles synchronously.
- **`flui-rendering`**: `CustomPainter::mouse_cursor` lets a custom painter request a cursor when its hit test matches a position.

### Fixed

- **`flui-widgets`**: `Form` autovalidation, joining an `AutovalidateMode::Always` form, and `AutovalidateMode::OnUnfocus` now skip disabled `FormField`s while explicit `validate()` still runs on them.
- **`flui-widgets`**: `Scrollbar` now shows `CursorIcon::Default` while hovering the thumb or track and while dragging the thumb, keeping the content cursor over the scroll view itself.
- **`flui-objects`**: `RenderAnimatedSize` dry layout now matches committed layout under zero-duration motion, and a resize that settles synchronously stays `AnimatedSizeState::Stable` so the next timed resize animates.
