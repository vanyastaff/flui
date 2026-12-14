### Changed

- **`flui-view`**: the build owner keeps the buffer its builds record their inherited reads
  into between drains, so a frame that rebuilds a dependent no longer allocates one. A steady
  inherited change takes 11 allocations a frame where it took 12 (`inherited_change_small`),
  and every frame that rebuilds anything allocates one less.
