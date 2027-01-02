### Changed

- Reduced per-frame hot-path overhead across `flui-foundation`, `flui-animation`, and `flui-layer`:
  - Replaced `catch_unwind` in `RecoveryScope::with_failure_latch` with an RAII unwind guard.
  - Added fast paths to `Notifier::deliver` to skip empty deliveries, unused `before` hooks, `retiring` borrows when empty, and containment on non-unique callback snapshot shares.
  - Added `active_slots` tracking to `AnimationRegistry` so `tick_all`, `has_running`, and `has_frame_demand` run in O(active) instead of scanning idle controllers.
  - Added a direct built-in curve and repeat sampling fast path in `AnimationController::tick_at`, folded `heard_animating` updates into `enqueue_delivery`, and added fused `Curve::transform_and_slope` for `Cubic`, `ThreePointCubic`, `Linear`, `FlippedCurve`, and `SharedCurve`.
  - Cached precomputed `Response` and `settles_at` on `SpringTrack`, and cached `settles_at`, `duration_secs`, and `inv_duration_secs` on `CubicBezierTrack`.
