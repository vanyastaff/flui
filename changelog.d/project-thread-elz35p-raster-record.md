### Added

- A capture of a test's window drawn by the engine (`TestWindow::drawn_by`) holds the `Raster`
  record: each draw the engine recorded for the scene, a line with its place, colour and clip. Two
  captures then tell a clip or a colour lowered wrongly from a fault of the replay or a shader.
- A capture's `Scene` record prints the camera, lights, meshes and cards of a 3D scene with what they
  show, and the `Debug` of a `FragmentProgram` and of a `ColorLut` tells their bytes by a hash.

### Changed

- `flui_layer::testing::Present` requires `present_recorded`, which draws a frame and answers what was
  recorded for it as text.
