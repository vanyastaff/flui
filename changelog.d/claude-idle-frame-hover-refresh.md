### Added

- **`flui-interaction`**: `HitRevision`, a stamp of what a hit test reads, and
  `MouseTracker::refresh_devices`, which probes nobody when it is handed the revision of the last
  refresh that probed and nothing has happened since that a probe would see: no motion, no
  annotation change, no failed hit test and no cursor publication still owed.
  `MouseTracker::forget_refresh` makes the next refresh probe again, for a caller whose hit tests
  answered only in part.
- **`flui-rendering`**: `PipelineOwner::hit_revision`, the stamp of the render tree's edits, its
  root, its committed paint passes and the scenes applied to it, `None` while a track still moves
  at the asked time.

### Removed

- **`flui-interaction`**: `MouseTracker::update_all_devices`; `refresh_devices(None, ..)` probes
  every device as it did.

### Fixed

- **`flui-runtime`**: a frame that changes nothing no longer hit-tests a resting mouse again. The
  hover refresh after a frame probes only when the tree, its paint records, an applied scene or
  a moving track could have changed what lies under the pointer, or when the last refresh's hit
  test failed: the dashboard's idle frame visits no hit-test node at 300, 1 000 or 3 000 rows
  (339, 1 039 and 3 039 before), and a screen of scrolling over 1 000 rows 3 088 (98 224
  before).
