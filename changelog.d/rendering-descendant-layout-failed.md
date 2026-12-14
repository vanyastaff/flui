### Fixed

- Exposed `descendant_layout_failed()` on `BoxLayoutContext` and `SliverLayoutContext` to distinguish a fresh descendant failure in the current pass (where paint skips the parent) from a previously poisoned descendant serving its stand-in.
- Guarded `SliverParts::commit` (all lazy slivers and resizing header), `RenderFirstThatFits`, `RenderSliverClip`, and `RenderWrap` so a pass with a fresh descendant failure does not commit shown state for hit-testing or semantics before paint shows it.
