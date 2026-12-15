### Fixed

- **`flui-native`**: a Wayland window resized by the compositor shows each new
  size with a frame drawn at it. It acknowledged every configure at once and
  committed it over its last frame, stretched; that commit took the frame
  callback of the frame under way, so a resize storm at 60 Hz showed only
  stretched frames, some replaced before they showed. A configure is now
  acknowledged when the frame laid out at its size starts and committed by
  that frame's present, or without a frame after 100 ms.
