### Changed

- `flui-objects`: replaced per-layout heap vectors in `RenderFlex` (`perform_layout`, `compute_dry_layout`, and `compute_dry_baseline`) with inline `SmallVec` storage so flex containers with up to eight children lay out without heap allocations.

### Fixed

- `flui-objects`: subtracted inflexible children's main-axis intrinsics and spacing before dividing a finite `main_extent` across flexible children in `RenderFlex` cross-axis intrinsic queries, and treated non-positive `FlexParentData::flex` values consistently as inflexible across layout and intrinsics.
