### Added

- **`flui-engine`**: `SlotTarget::Standing` is a slot whose image the engine keeps from frame to frame and
  lends through `GpuContext::standing_image`. A small change redraws its damage alone, a frame of nothing
  new submits nothing, and a frame of a new size leaves the old image lent until it is drawn without a
  fault. In a browser, which tells of a fault after the frame, the old image goes with the new frame.
