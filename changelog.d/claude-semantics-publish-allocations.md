### Changed

- **`flui-semantics`**: an incremental accessibility publish keeps its lists of changed nodes and
  offers between flushes and moves the delivered nodes into its mirror instead of copying them,
  so a steady label change takes 6 allocations a frame where it took 11
  (`semantics_change_small`).
