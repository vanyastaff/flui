### Changed

- `RenderError` in `flui-rendering` has the variants `RefusedExtent` (the render object, the item's index and the extent refused) and `OverlappingChildren` (the render object and the two children). `RenderSliverVariedExtentList` and `RenderTreeSliver` fail with the first for an extent that is not finite or is negative, and `RenderGrid` with the second for two children that name overlapping cells, in place of a `ContractViolation` that named neither.
