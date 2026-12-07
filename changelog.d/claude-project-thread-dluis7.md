### Added

- **`flui-layer`**: `ContentBuilder::mark` and `ContentBuilder::truncate` return a content being
  built to an earlier place.
- **`flui-painting`**: `Canvas::placement_used` reports that the recording being made set the
  canvas transform outright or read where the canvas is (`set_transform`, `transform_matrix`,
  `bounds`).
- **`flui-view`**: `#[view(always_rebuild)]` on a derived view declines the comparison below.
- **`flui-painting`**: `DisplayList::draws_as` answers whether two lists draw the same, command by
  command, with the scratch `CommandValues` it compares through.
- **`flui-platform`**: `PlatformWindow::take_lost_contents` reports once that the system discarded
  the window's pixels; its default answers `false`.

### Changed

- **`flui-rendering`**: a paint leaves out of the scene the children a clip of their parent's
  fragment hides, and does not walk the clean ones (ADR-0411). A hover over one row of a
  scrolled 3 000-row column repaints the rows in view. Under a transform that is a render
  object's effect nothing is left out, and neither is a child whose paint sets or reads the
  canvas transform.
- **`flui-rendering`**: a render object above a change in its repaint boundary keeps its recording
  when it records the same commands again (ADR-0304 §2), so the change damages what changed and
  not every background above it. A hover in a window without repaint boundaries no longer
  redraws the window.
- **`flui-view`**: a view that derives `StatelessView` or `StatefulView` and is `PartialEq` is
  not built again when its parent offers an equal view (ADR-0412). A view whose `PartialEq`
  does not see everything its `build` reads (a field it ignores, a shared `Rc<RefCell<_>>` or
  `Rc<Cell<_>>` it reads) stops rebuilding with its parent: mark it `#[view(always_rebuild)]`,
  or read the value through a signal. The element takes the equal view it is offered, so
  `ViewState::did_update_view` is given the view held before, and a later build reads the
  fields of the latest one.

### Fixed

- **`flui-rendering`**: a layout root whose layout fails for good marks its boundary for
  paint, as a layout that finishes does, so what it laid out before failing is painted.
- **`flui-native`**: an X11 window reports the pixels an `Expose` says the server discarded
  (`PlatformWindow::take_lost_contents`), and the desktop runner draws its next frame in full, so
  a window uncovered or first mapped on a server without a compositor shows its content again.
