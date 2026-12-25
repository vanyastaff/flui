### Added

- `Camera3d::orthographic`, and `eye`, `target` and `projection` to change a camera.
- `DecodedImage::new`, for an image provider that answers with fewer pixels than its source has.
- `ParagraphSpec::new` with a builder method for each field, `Synthesis::new`, `SurfaceKey::new`,
  `TrackSettled::new`, `TrackTicks::new`, `SliverSlot::new`, `SliverCrossAxisParentData::new` and
  `SliverGridLayout::new`.
- Builder methods for the fields that had none: `StrutStyle::with_font_family_fallback`,
  `with_leading`, `with_font_weight` and `with_font_style`, `TextConstraints::with_max_height`,
  `SliverConstraints::with_viewport_main_axis_extent`, `with_remaining_cache_extent` and
  `with_cache_origin`.

### Changed

- **Breaking:** the structs of `flui-painting`, `flui-layer` and `flui-rendering` that may come to
  hold more are `#[non_exhaustive]` (`TextSpan`, `BoxShadow`, `Paint`, `LinearGradient`,
  `SliverConstraints`, the parent data and others): build one with its constructor and builder
  methods instead of a literal, and end a pattern over it in `..`. Its fields stay public to read and
  to assign. A struct whose fields are its definition (`Alignment`, `BoxConstraints`, `ColorStop`)
  keeps its literal, and says why on its declaration
  ([ADR-0535](/docs/adr/ADR-0535-a-public-struct-is-open-unless-its-fields-are-its-definition.md)).
