### Added

- **`flui-engine`**: a frame's passes carry debug groups, so a capture in RenderDoc, PIX or Xcode
  reads as a tree of the frame, its layers, filters, clip masks and presentation. They are
  encoded in builds with debug assertions and, in a release build, with the new `debug-groups`
  feature.
