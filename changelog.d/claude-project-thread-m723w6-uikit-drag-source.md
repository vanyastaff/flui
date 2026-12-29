### Added

- **`flui-native`**: a drag leaves an iPad or iPhone window when the system lifts the item under the finger:
  into another application with its files, links, text, images and an application's own types, and into another
  window of the application, where a move is permitted.
- **`flui-platform`**: `WindowHandler::lift` answers a platform that starts drags itself with the
  `OsDragRequest` of a press; `OsDragRequest::with_bounds` and `with_begin_hook` say where the item is and hear
  that it left.
- **`flui-interaction`**: `DragAndDrop::prepare` checks a drag and serializes its offer before the press is
  taken, `PreparedDrag::start` starts it, `MultiDragGestureRecognizer::on_lift` answers a platform's lift, and
  `DragObserver::lifted` and `left` tell a source that the platform draws the drag and carries it away.

### Changed

- **`flui-platform`**: `OsDragStart::AtLift` is a variant of its own, and `AtStart` loses `eager_data`: a start
  at the platform's own start makes its representations then.
- **`flui-platform`** (breaking): a `WindowHandler` implements `lift`, `OsDragParts` gains `bounds` and `on_begin`,
  and `DragMoment` gains `Lift`.
- **`flui-widgets`**: a context menu over a `Draggable` that the system lifts stays open until the item is
  carried away.

### Fixed

- **`flui-widgets`**: the feedback of a `Draggable` comes back when the system refuses to start the drag that left
  its window.
