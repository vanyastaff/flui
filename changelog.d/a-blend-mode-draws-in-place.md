### Changed

- **`flui-engine`**: a shape, a path or a gradient under `Screen`, `Multiply` or a Porter-Duff mode is a draw of the pass
  its neighbours share. `Screen` and `Multiply` took two passes and a copy of what is under them for each draw, and any
  other mode ended the pass
  ([ADR-0527](/docs/adr/ADR-0527-a-blend-mode-is-a-factor-of-the-source-and-a-weight-of-what-is-under-it.md)).
  `Multiply` still takes the copy on a device without a second blend source, and for an image, a layer and a
  fill by a shader on every device.
- **`flui-engine`**: the triangles of one mesh that lie over each other blend one after another under `Screen`, and under
  `Multiply` on a device with a second blend source; the sprites of one atlas do so under `Screen`. Under the other modes
  drawn in place they did already.
- **`flui-engine`**: on a surface that holds values above 1.0, `Screen` leaves what is above 1.0 in the destination where
  the source is dark, and leaves white where a source above 1.0 lies over it.
- **`flui-painting`**: `BlendMode::Screen` is `CoverageClass::Absorbing`, and `BlendMode::is_advanced` answers `false` for it.

### Removed

- **`flui-painting`**: `BlendMode::is_porter_duff`. `BlendMode::coverage_class` says what a renderer asks of a mode.
