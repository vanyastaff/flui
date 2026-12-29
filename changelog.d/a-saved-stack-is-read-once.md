### Changed

- A `Restore` reads its stack once for all the runs parked in it, so a large saved stack opens in time
  that grows with its length and not with its square.
