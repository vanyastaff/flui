### Changed

- Removed the unsound `Eq` implementation on `flui_foundation::geometry::Matrix4` (floating-point `NaN != NaN` violates reflexivity) and boxed `Transform::Matrix(Box<Matrix4>)` to shrink `Transform` to 40 bytes.
- Guarded `Matrix4::as_translation` and `Matrix4::is_translation_only_with_epsilon` against non-finite translation components and tolerances.
- Eliminated per-element mutex locks on the synchronous `flui-view` build path by adding lock-free pending and premise fast paths to `ExternalBuildInbox` and batching `FrameWake::AfterPass` once per pass.
- Reused `ScopeMemo` during scoped `BuildOwner` drains, avoided empty-map hashing in `KeepAliveHolds::forget_holder`, restricted `SparseChildren::retain_band` to out-of-band ranges on a stack buffer, and downgraded per-render-build `tracing::info!` to `tracing::trace!`.
- Added a withdrawal-counter fast path to `Notifier::deliver` to skip per-listener membership checks when no listener was removed during delivery.

### Fixed

- Fixed `Rect::is_empty`, `Size::is_zero_area`, `Rect::intersect`, `Rect::center`, `Circle::overlaps`, `RRect::normalized`, and `RSuperellipse::normalized` handling of `NaN`, negative, infinite, and large finite coordinates and radii.
- Eliminated the deep `Transform` clone inside `Transform::decompose`.
