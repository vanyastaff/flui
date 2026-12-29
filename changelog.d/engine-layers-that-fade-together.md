### Changed

- **`flui-engine`**: layers with an opacity that share no pixel, such as cards that fade in, draw their contents in one
  render pass and are composited in the pass of what follows, where each took two passes.
