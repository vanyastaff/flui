### Added

- **`flui-widgets`**: `BlendGroup` composites what its child paints as one group, with a blend mode and an
  opacity, and `Mask` shows its child through the alpha of another widget. Another mode or opacity is
  drawn without a paint of the child, except where it hides the group, shows it again, or takes a mode
  that reaches past the group's content from one that does not, or back
  ([ADR-0447](/docs/adr/ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md)).
- **`flui-objects`**: `RenderBlendGroup` and `RenderMask`.
- **`flui-rendering`**: `PaintOpacity::with_blend` and `PaintOpacity::isolated`: a node and a scope of
  `PaintContext::with_opacity` state the mode their group is composited with, and that it is a group
  whatever its mode and alpha.
- **`flui-layer`**: `GroupComposite`, the alpha, the mode and the isolation of a group as one value that says
  whether it changes nothing, hides its content or reaches past it.

### Changed

- **`flui-layer`**: `OpacityLayer` holds its `GroupComposite` whole. `OpacityLayer::group` takes one with an
  offset in place of `with_blend`, `composite` and `composite_at` answer it in place of `blend` and
  `alpha_at`, and damage under a mode that reaches past its content is all its clips allow, not the whole
  surface.

- **`flui-layer`**: an `OpacityLayer` built with an alpha that is not a number hides its content, as a
  `PaintOpacity` does; it was opaque.

### Removed

- **`flui-layer`**: `OpacityLayer::{alpha_at, transparent, opaque, is_invisible, is_opaque, blend, with_blend}`; ask
  `layer.composite()`.
