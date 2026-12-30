### Added

- **`flui-driver`**: `time_line::Segment::breakdown` tells what the time of a segment went to: build,
  layout, paint and the rest with nothing counted twice, the raster and the GPU, and each kind of
  work on each subject by the time it took itself. `Segment::first_steps` leaves out the steps of
  later redraws.

### Changed

- **`flui inspect`** has a look of its own, light and dark with the system: denser panels, thinner
  controls, and colour kept for what was measured. The "Time line" tab names its rows, has a ruler,
  tints the owners' work past the display's period, and tells under the chart how the time of a
  frame splits by kind of work and which five widgets or render objects took the most of it. A frame
  clicked in the strip is shown on the chart.
