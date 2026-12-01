### Changed

- A repaint of a parent that paints its children first to last, outside any
  fragment scope, no longer allocates a list of them: the order is counted,
  and spelled out only from the first child that leaves it.
