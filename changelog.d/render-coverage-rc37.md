### Added

- `GeometryObserver` in `flui-widgets`: reports its child's size and its top-left corner in the
  window, as an `ObservedGeometry`, once after the first frame that paints the child and after
  each frame that changed either, from the post-frame lane, so the callback may write signals. A
  frame that neither resized nor moved the child runs no callback and asks for no frame; a
  rebuilt observer reports to its latest callback, a disposed one to none, and a callback that
  panics is contained and the observer reports its next change; a report the panic put off
  runs nothing when the child is back where it was last reported. A child taken offstage is not
  reported until it is painted again, and a window shown again after it was hidden reports only
  what changed meanwhile. A change of the window's scale factor that leaves the child's logical
  geometry as it was runs no callback.
