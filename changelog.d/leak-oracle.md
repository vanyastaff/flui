### Added

- The end of a `flui::testing::scenario::Tester` test fails `left_behind` when the window's
  element, render or semantics tree still holds a node once the root is unmounted, and names the
  tree and the count. A window hidden at the end runs no frame, so its semantics tree is not
  counted.

### Fixed

- A root render object that is removed or replaced takes the semantics nodes it built with it at
  the next frame, and the stale tree asks for that frame
  (`PipelineOwner::has_stale_semantics`). The tree kept the old root's nodes, which assistive
  technology still read.
