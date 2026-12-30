### Changed

- `GlyphContent::Msdf` carries a `FieldFineness`: how many texels of the field lie along one of the canonical
  size. A rasterizer of your own that makes distance fields at `MSDF_CANONICAL_SIZE` answers
  `GlyphContent::Msdf(FieldFineness::Once)`, and a renderer divides an image's size and bearings by
  `FieldFineness::texels` ([ADR-0620](/docs/adr/ADR-0620-a-letter-of-thin-strokes-has-a-distance-field-as-fine-as-its-outline-takes.md)).

### Fixed

- A hairline face drawn in a large headline, turned or zoomed keeps the shape of its letters: Inter Thin at 480 pixels
  was drawn up to several pixels off its outline.
