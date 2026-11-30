### Added

- `flui_testing::frame`: `Frame::capture` takes the record of each seam of the frame a headless
  window presented (`Seam::Build`, `Configuration`, `Layout`, `Paint`, `Scene`) as a
  `FrameCapture`, and `FrameCapture::divergence` names the seams two captures part at: each
  seam whose record differs while every seam it reads (`Seam::reads`) is equal (ADR-0406 §1,
  §2). A record holds no id, address or dirty flag, so two mounts of one view capture alike.
- `flui_foundation::testing::seam`: `Record`, the writer of a seam's record, a node a line,
  over the tree's snapshot, with `Kept` and `Names`, which say what of a node it
  prints.
- `flui_view::testing::seam::build` and `flui_rendering::testing::seam::{configuration, layout,
  paint, write_command}`: the records of the seams each crate computes, with `OWED_FACTS`
  and `LAYER`, what the `Layout` record leaves out and what a layer's line keeps.

### Fixed

- `flui_foundation::inspect::snapshot` records a panic raised while a tree writes what it
  knows of a node (a view key whose `Debug` panics) on that node as `inspect_failed`, as it
  does a panic of the node's `inspect`. Before, that panic left the snapshot.
