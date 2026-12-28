### Added

- `Camera3d::orthographic`, and `with_eye`, `with_target` and `with_projection` to change a camera.
- `DecodedImage::new`, for an image provider that answers with fewer pixels than its source has.
- `HitTestOutcome::with_pointer_target` and `with_cursor`.
- `ParagraphSpec::new` and its builder methods, `Synthesis::new`, `SurfaceKey::new`,
  `TrackSettled::new`, `TrackTicks::new`, `SliverSlot::with_semantic`,
  `SliverCrossAxisParentData::new`, `CellParentData::new`, and `SliverGridLayout::new` with its
  builder methods.
- `InlineBoxSpec::new` and its builder methods, `PlaceholderDimensions::new` and
  `with_baseline_offset`.
- `StrutStyle::with_font_family_fallback`, `with_leading`, `with_font_weight` and `with_font_style`,
  `TextConstraints::with_max_height`, `ScrollWindow::with_cache_before` and `with_cache_after`,
  `SliverConstraints::with_viewport_main_axis_extent`, `with_remaining_cache_extent` and
  `with_cache_origin`.

### Changed

- **Breaking:** the structs of `flui-painting`, `flui-layer` and `flui-rendering` that may come to
  hold more are `#[non_exhaustive]` (`TextSpan`, `BoxShadow`, `Paint`, `LinearGradient`,
  `SliverConstraints`, the parent data and others): build one with its constructor and builder
  methods instead of a literal, and end a pattern over it in `..`. Its fields stay public to read and
  to assign. A struct whose fields are its definition (`Alignment`, `BoxConstraints`, `ColorStop`)
  keeps its literal, and says why on its declaration
  ([ADR-0556](/docs/adr/ADR-0556-a-public-struct-is-open-unless-its-fields-are-its-definition.md)).
- **Breaking:** `Camera3d::up` is `with_up` and `Camera3d::clip_planes` is `with_clip_planes`.

### Removed

- **Breaking:** `GlyphInfo`, which nothing returned, and `LineMetrics::new`: a layout makes the
  metrics of its lines.
