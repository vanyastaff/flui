### Added

- **`flui-widgets`**: a fling, a turn of the wheel and `animate_to` go on for up to 300 ms while the
  application is busy, on Wayland, X11 and Windows: the raster thread moves the content, its pinned headers
  and the thumb of the scrollbar along the path of the run, with nothing to turn on. A scroll view under a
  `NestedScroll` of the application waits for it, as does a run with motion reduced
  ([ADR-0639](/docs/adr/ADR-0639-a-run-of-a-scroll-states-the-way-ahead-of-it-and-the-raster-side-drives-it.md)).
- **`flui-animation`**: `AnimationController::samples_ahead` tells where a run will be (`MotionSample`), and
  `AnimationRegistry::screen_time` when the window draws motion between frames (`ScreenTime`).
- **`flui-layer`**: `PathTrack`, `ScrollTrack`, `ScrollRange` and `TransformTrack::scrolled`, a motion in samples and the
  scroll of a viewport along one. `flui-rendering` paints over it with `PaintContext::in_scrolled_space`, and
  `RenderObject::keeps_hits_at` lets a node keep a hit from content that went on by itself.
- **`flui-rendering`**: `ScrollOffsetWriter::set_pixels_along` and `withdraw_path` state where a run goes on and take
  it back, `ScrollPosition::track`, `track_shown`, `takes_paths` and `listen_offset` tell what follows, and a `ViewportOffset` of an
  application takes part by `path_ahead` and `commit_track`. A sliver of an application whose picture changes with
  the offset otherwise than by moving along says how far it does by `SliverGeometry::with_moves_along`
  (`MovesAlong`, `Hooks::moves_along`), and its viewport stops there until the frame.

### Changed

- **`flui-rendering`**: `PaintContext::paint_child_in_own_space` takes a `StaysWithin`, over which stretch of
  the scroll the child keeps its place in the window; `StaysWithin::ALWAYS` is what it was. It is
  `flui::rendering::StaysWithin` too.
- **`flui-rendering`**: `SliverConstraints` has the fields `edge_distance`, `preceding_obstruction` and `starts_viewport`, which a
  sliver that lays out another hands on with its own share added (`SliverConstraints::with_edge`).
- **`flui-rendering`**: `SliverGeometry` has the field `moves_along`, and `FragmentOp::PushMove` a track.
- **`flui-layer`**: `TransformTrack` is `Clone` and no longer `Copy`, since a scroll shares its samples.

### Fixed

- **`flui-widgets`**: a press, a wheel or a key that comes while a run is late for its frame starts from the
  offset the window shows, not from the one of the last frame.
