### Changed

- `flui-native`: an animated or scrolled window on Windows, macOS, X11 and Wayland shows newer input: a frame starts as late before
  its refresh as the window's frames allow, instead of as soon as the swap chain or the compositor takes another. The host measures
  how long each took, on the GPU too, and chooses the lead that costs least, where a refresh without a new frame weighs
  as much as 128 frames seen a refresh sooner. `FrameLatency::Balanced` therefore means at most two frames in flight, one
  where that is enough; `Low` stays one. `FrameRequest::vsync` and `target_present` name the refresh such a frame follows and
  the one it is for, so animations move on as the display does (ADR-0514).

### Added

- `flui-platform`: `SurfaceTarget::frame_gpu_time_notify` tells a window's host how long the GPU took for a frame. A
  target that wraps another passes it on.
- `flui-engine`: `testing::FakeWindow::gpu_times` lists what a window was told so.
