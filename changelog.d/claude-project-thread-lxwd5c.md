### Fixed

- **`flui-native`**: a Wayland window resized by the compositor shows each new
  size with a frame drawn at it. It acknowledged every configure at once and
  committed it over its last frame, which the viewport stretched, and that
  commit replaced the frame under way before it showed. A configure that only
  sizes the window is now acknowledged when the frame laid out at its size
  starts and committed by that frame's present; with a viewport, one no frame
  takes up within 100 ms is committed without a frame. A configure that
  changes the window's states is committed at once, as before.
