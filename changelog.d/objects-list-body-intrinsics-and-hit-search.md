### Fixed

- `RenderListBody` computes vertical intrinsic heights by summing children on vertical axes and taking the maximum on horizontal axes, and accumulates reversed-direction offsets from zero to prevent floating-point ordering drift.

### Changed

- `RenderListBody::hit_test` searches its children's laid-out rects in O(log n) when every child stays in its size (ADR-0440).
