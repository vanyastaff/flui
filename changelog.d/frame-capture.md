### Added

- `flui_testing::frame`: `Frame::capture` takes the record of each seam of the frame a headless
  window presented (`Seam::Build`, `Configuration`, `Layout`, `Paint`, `Scene`) as a
  `FrameCapture`, and `FrameCapture::divergence` names the seams two captures part at: each
  seam whose record differs while every seam it reads is equal (ADR-0406 §1, §2). A record
  holds no id, address, dirty flag or count of work, so two mounts of one view capture alike.
- `flui_foundation::testing::seam`: `Record`, the writer of a seam's record, a node a line,
  over the tree's snapshot.
- `flui_view::testing::seam::build` and `flui_rendering::testing::seam::{configuration, layout,
  paint, write_command}`: the records of the seams each crate computes.
