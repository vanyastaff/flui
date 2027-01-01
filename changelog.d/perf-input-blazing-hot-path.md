### Changed

- Reduced per-event overhead on high-polling-rate pointer and keyboard hot paths across `flui-interaction` and `flui-native`: in-place `MoveCoalescer` coalescing with O(1) `has_queued` / `queued_count`, `FxHashMap` backing and unchanged-region fast path in `MouseTracker`, steady-state O(1) capacity check in `PointerEventResampler::enqueue`, fewer redundant DOM `getModifierState` calls on web, direct XKB modifier indexing and lazy keysym UTF-8 decoding on Linux, and zero-fallback-allocation `WM_KEYDOWN` handling on Windows.

