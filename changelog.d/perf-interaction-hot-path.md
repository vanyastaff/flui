### Changed

- Eliminate hot-path heap allocations and redundant per-event math in `flui-interaction`: allocate `PointerEventResampler` lazily only when resampling is enabled, dispatch ephemeral pointer hit paths inline via `SmallVec` without `lane.routes` insert/remove churn, use `SmallVec` in `dispatch_hover_interleaved`, precompute `LocalEventTransform` on `ScrollRoute` and `PanZoomRoute` instead of checking `is_invertible()` on every tick, and skip redundant slop `hypot()` calculations in `DragGestureRecognizer::handle_move` once started or past slop.
