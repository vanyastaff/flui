### Fixed

- On Wayland, a drag over a window ends when the compositor removes the seat it is on: the window
  hears `DragDropEvent::Exited`, where it kept its drop area lit until the next drag.
