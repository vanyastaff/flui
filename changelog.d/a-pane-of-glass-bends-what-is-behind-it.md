### Added

- **`flui-widgets`**, **`flui-objects`**, **`flui-layer`**, **`flui-painting`**, **`flui-engine`**:
  `BackdropFilter::lens(GlassLens)` makes the pane a piece of glass: its rim bends what lies behind it, parts
  its colours and returns light, in the pass and from the blur the pane has without one
  ([ADR-0576](/docs/adr/ADR-0576-a-pane-of-glass-bends-what-is-behind-its-rim-where-its-quad-reads-the-backdrop.md)).
  `CornerCurve` and `RimLight` say how its corners run and what light falls on it.

### Changed

- **`flui-rendering`**: `with_backdrop_filter` takes the lens of the pane, `None` for one that is flat.
