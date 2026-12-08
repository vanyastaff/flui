### Added

- **`flui-testing`**: `Frame::transforms` reads the matrix of each transform layer the window
  presented, so a scenario test checks what a rotation, scale or slide painted without the
  widget harness's `LaidOut::transform_layer_matrices`.
