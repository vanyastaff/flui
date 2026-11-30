### Added

- `flui_testing::frame`: `Frame::capture` takes the record of each seam of the frame a headless
  window presented (`Seam::Build`, `Configuration`, `Layout`, `Paint`, `Scene`) as a
  `FrameCapture`, and `FrameCapture::divergence` names the seam two captures part at: the first
  whose record differs while every seam it reads is equal (ADR-0406 §1, §2). A record holds no id,
  address, dirty flag or count of work, so two mounts of one view capture alike.
- `flui_foundation::testing::record`: `Record`, the writer of a seam's record, a node a line.
- `flui_view::testing::record::build` and `flui_rendering::testing::record::{configuration,
  layout, paint, write_command}`: the records of the seams each crate computes.
