### Added

- **`flui-widgets`**: a fling, a turn of the wheel and a scroll by key go on for up to 240 ms while the
  application is busy, on Wayland, X11 and Windows: the raster thread moves the content, its pinned headers
  and the thumb of the scrollbar along the path of the run, with nothing to turn on. A scroll view under a
  `NestedScroll` of the application waits for it, as does a run with motion reduced
  ([ADR-0637](/docs/adr/ADR-0637-a-run-of-a-scroll-states-the-way-ahead-of-it-and-the-raster-side-drives-it.md)).
- **`flui-animation`**: `AnimationController::samples_ahead` tells where a run will be, and
  `Vsync::screen_time` when the window draws motion between frames.
- **`flui-layer`**: `PathTrack`, `ScrollTrack` and `TransformTrack::scrolled`, a motion in samples and the
  scroll of a viewport along one. `flui-rendering` paints over it with `PaintContext::in_scrolled_space`, and
  `RenderObject::keeps_hits_at` lets a node keep a hit from content that went on by itself.

### Changed

- **`flui-rendering`**: `PaintContext::paint_child_in_own_space` takes a `StaysWithin`, over which stretch of
  the scroll the child keeps its place in the window; `StaysWithin::ALWAYS` is what it was.
- **`flui-layer`**: `TransformTrack` is `Clone` and no longer `Copy`, since a scroll shares its samples.

### Fixed

- **`flui-widgets`**: a press, a wheel or a key that comes while a run is late for its frame starts from the
  offset the window shows, not from the one of the last frame.
