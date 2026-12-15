### Added

- **`flui-widgets`**: `VisibilityObserver` reports `ObservedVisibility { fraction, visible_rect }`,
  how much of its child the clips above it leave in the window, after a frame in which the
  fraction crossed one of its `VisibilityThresholds` (validated by `try_new`; by default the one
  crossing between nothing shown and something shown), and `.margin(..)` grows or shrinks the
  clip the fraction is taken against (an inset that is not finite counts as zero). Under a
  rotation the fraction is that of the rectangle that covers the child; a sibling painted over
  the child, a pinned header included, is not counted. A rebuild with other thresholds or another
  margin is read after its frame. Also in `flui::widgets` and `flui_sdk::widgets`.
- **`flui-rendering`**: `LeaderGeometry` carries the leader's `transform` into the window and its
  paint `clip`, in logical pixels, and a `LeaderWatch` reports a frame that changes either. A
  reading apart from the one held by rounding alone, a stationary leader at a new scale factor
  among them, is not reported.
- **`flui-layer`**: `SceneVersion::leader_placement` and `LeaderPlacement`: the map from a
  leader's local space onto the surface and the part of the surface the clips on its chain leave
  it; no placement where a clip on the chain has no rect on the surface.

### Changed

- **`flui-widgets`**: the toolbar of a text field's or a selection area's handles is placed again
  for any change of the transform above the end it follows, a scroll included, and not for a
  change of the clips around the end alone or of the scale factor alone.

### Fixed

- **`flui-rendering`**: the documentation of `PresentedPlacement::clip` says it is the approximate
  paint clip, which a viewport narrows by a pinned sliver's overlap, not the clip the scene cuts
  pixels with.
