### Changed
- `flui-engine`: cull wholly off-scissor paragraphs against `ShapedParagraph::ink_bounds()` before registering font faces or rasterizing masks/MSDF glyphs into `TextAtlas`.
- `flui-engine`: skip redundant `set_pipeline` binds between consecutive `CardScene3d` cards with the same `double_sided` flag.
