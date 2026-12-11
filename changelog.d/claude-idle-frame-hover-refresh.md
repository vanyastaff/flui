### Added

- **`flui-interaction`**: `HitRevision`, a stamp of what a hit test reads, and
  `MouseTracker::refresh_devices`, which re-checks each resting mouse only when the stamp it is
  handed differs from the last refresh's or the mouse moved since.
- **`flui-rendering`**: `PipelineOwner::hit_revision`, the stamp of the render tree's writes, its
  root and its committed paint records, `None` while a track still moves at the asked time.

### Fixed

- **`flui-runtime`**: a frame that changes nothing no longer hit-tests a resting mouse again. The
  hover refresh after each frame probes only when the tree, its paint records, an embedded
  surface's root or a moving track could have changed what lies under the pointer: the
  dashboard's idle frame visits no hit-test node at 300, 1 000 or 3 000 rows (339, 1 039 and
  3 039 before), and a screen of scrolling over 1 000 rows 3 088 (98 224 before).
