### Added

- **`flui-platform`**: `FrameRequest::content_lost`, set when the platform discarded what the
  window showed; the UI runtime then publishes its retained scene with full damage, so the whole
  window is drawn and presented again though nothing in the tree changed, with no layer painted or
  recorded again.

### Fixed

- **`flui-native`**: an X11 window with no compositing manager is drawn again where it is mapped
  or uncovered. Its `Expose` frame presented nothing when no content had changed, so the window
  kept showing what lay there before; a window revealed after its first frame could stay one flat
  colour, since that frame was drawn before the map.
