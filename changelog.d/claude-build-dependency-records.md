### Changed

- **`flui-view`**: a build's inherited lookups are edges of the reactive graph's ledger from the
  lookup on, so a frame that rebuilds a dependent allocates no buffer for them. A steady
  inherited change takes 11 allocations a frame where it took 12 (`inherited_change_small`),
  and every frame that rebuilds anything allocates one less.
