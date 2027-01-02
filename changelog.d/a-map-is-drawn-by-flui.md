### Added

- **`flui-map`**, `flui::map` behind the facade's `map`: a map drawn by FLUI from the tiles of a
  server the application names, the same on every system (ADR-0613). `Map` holds where it is looked
  at and goes where it is told (`go_to`, `show`), `MapView` shows it with every gesture of
  `InteractiveViewer`, two controls and the words the source asks for, and `MapMarker` stands any
  widget at a place of it. A pan over tiles that are there builds nothing and lays out nothing; the
  tiles of the place a fling ends at are asked for first; a tile that lacks is stood in for by the
  ones above and below it.
- **`flui-widgets`**: `scene`, the gestures of `InteractiveViewer` for a scene with rules of its own:
  `SceneRules` says what a place is and where a step leads, `SceneController` holds the place, sends
  the scene to another (`go`), stops it (`stop`) and tells where a move comes to rest (`rests_at`).
  `SceneGestures::over` takes what lies over the scene and is pressed for itself.
- **`flui-widgets`**: `MatrixTransition`, which shows its child through a matrix an animation holds.
- **`flui-animation`**: `AnimationRegistry::is_advancing`, whether a run started on a clock gets ticks now:
  not on one that is muted or closed.

### Changed

- **Breaking:** **`flui-widgets`**: `ControlPlacement` has a third case, `Over`, which puts the
  controls of a gesture's alternatives over the content, in its upper corner. A `match` over it
  names it too.
- **`flui-widgets`**: what takes the focus in an `InteractiveViewer` is brought into its view, as a
  list brings a row. A fling of a viewer is over once half a pixel of its way is left; it took three
  more seconds of frames that moved nothing. A place written to its controller between two
  frames ends the fling there, as it ended a way back inside the bounds; one written by a listener
  as it hears of a step corrects the step, as before.
- **`flui-app`**: a native application's HTTP client says its id in `User-Agent` (its name where it
  declares no id), without a version, on a request that has none of its own: servers of map tiles
  refuse one that does not say who asks. In a browser the page's own stays.
- **`flui`**: `platform::http` names `HttpCapability`, which a test of an application replaces.
