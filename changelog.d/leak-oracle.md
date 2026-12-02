### Added

- The end of a `flui::testing::scenario::Tester` test fails `left_behind` when the window's
  element, render or semantics tree still holds a node once the root is unmounted, and names the
  tree and the count.

### Fixed

- Removing a pipeline's root render object empties its semantics tree at the next frame. The tree
  kept the removed root's nodes, which assistive technology still read.
