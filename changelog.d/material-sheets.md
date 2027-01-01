### Added

- `Material::side` and `RenderPhysicalModel::with_side`: a line along the surface's shape, over its fill and under its child, read live at paint. The `flui` facade holds the look of the Material catalog as golden sheets in the light and the dark theme.

### Changed

- **BREAKING:** `InteractiveNode::focus_ring` and `RenderInteractive::with_focus_ring` take the outline the ring follows (`SurfaceOutline`), so a ring on a pill or a circle is no longer a square. `flui_layer::testing::Rasterize::rasterize` takes the time the tracks are drawn at.
- The line of a hovered or pressed `Chip` is tinted by its state layer, as an outlined button's is.

### Fixed

- `OutlinedButton` draws its outline: `ButtonStyle::side` was resolved and never painted.
- A tab's icon takes the colour of its label and stands with it in the middle of the bar, the text of a disabled `TextField` fades, the content of a dialog is `on_surface_variant`, and the bars of a linear progress indicator have round ends, as Material 3 has them.
- `StillFrame::golden` and `StillFrame::screenshot` draw what the raster side animates (a progress indicator, an implicit animation) at the instant the frame is held at; it stood at rest there.
