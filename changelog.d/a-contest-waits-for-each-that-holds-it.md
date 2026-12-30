### Fixed

- **`flui-interaction`**: a tap on two `GestureDetector`s with `on_double_tap`, one in the other, within one with
  `on_tap` is no longer lost. The first of the two to give up waiting ended the hold of both, and the contest went
  to the second, which then gave up too. `GestureArenaEntry::hold` and `release` are each member's own: the end of the
  contact settles a held contest when the last that holds it lets go.
- **`flui-interaction`**: a tap that waited for a double tap is not told to a `GestureDetector` that is leaving the tree
  with the one that waited. The end of the hold of a double tap or a tap of several fingers that is cancelled settles
  the contest after what cancelled it, and `flui-runtime` settles the contests a turn left where that turn ends.
