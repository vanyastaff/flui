### Added

- **`flui-animation`**: `AnimationController::set_tick_demand` takes a `TickDemand`, which tells when a run wants its
  next tick where that is later than the next frame, and `Vsync::next_tick` tells it for a registry (`NextTick`).
- **`flui-rendering`**: `ScrollPosition::listen_at_frames` hears the offset at the frames the tree makes, and
  `is_heard_at_each_step` tells whether somebody listens to each step of a run.

### Changed

- **`flui-widgets`**: on Wayland, X11 and Windows a list that coasts asks the application for a frame only when it
  needs rows, a tenth of a second apart at most until the run comes to rest, and the raster thread draws each refresh
  between them. Who
  listens to `ScrollController::listenable` has a frame at each refresh, as before; who reads `offset` without listening may
  read one a tenth of a second old, or 304 ms as the list comes to rest
  ([ADR-0641](/docs/adr/ADR-0641-a-run-that-the-window-shows-by-itself-asks-for-its-frame-when-it-needs-one.md)).
