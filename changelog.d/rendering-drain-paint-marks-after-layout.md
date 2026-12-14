### Fixed

- `FramePass<PaintPhase>::run_paint` now drains `DirtyKind::Paint` and `DirtyKind::CompositedLayerUpdate` marks raised in the local dirty inbox during layout before painting, so custom painters behind a repaint boundary repaint in the same frame that placed them.
