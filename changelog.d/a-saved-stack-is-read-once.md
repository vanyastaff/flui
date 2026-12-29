### Changed

- A `Restore` reads its stack once for all the runs parked in it: how often it compares
  nest prefixes grows with the length of a saved stack, not with its square.
