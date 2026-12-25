### Added

- **`flui-platform`**: `SurfaceTarget::frames_settled_notify`, which the
  renderer calls with the stamp of a frame that ends without a present and the
  app runner with `None` once no frame of the window is on its way to one. A
  host that waits on the frame under way (Wayland) stops waiting; the default
  does nothing.

### Fixed

- **`flui-native`**: a Wayland window resized by the compositor shows each new
  size with a frame drawn at it. It acknowledged every configure at once and
  committed it over its last frame, which the viewport stretched, and that
  commit replaced the frame under way before it showed. A configure that only
  sizes the window is now acknowledged when the frame laid out at its size
  starts and committed by that frame's present, and a frame that presents
  nothing no longer holds it back for 100 ms. With a viewport, one no frame
  takes up within 100 ms is committed without a frame; without one it waits
  for its frame and is never acknowledged while another frame may still
  present. A configure that changes the window's states is committed at once,
  as before.
