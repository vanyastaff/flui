### Changed

- **`flui-engine`**: text under a moving scale or rotation, a rotated, skewed or non-uniform
  transform, or above 64 device pixels per em is drawn from its glyphs' canonical distance fields,
  and text at rest on the device grid up to that size keeps hinted masks, so a zoom, a spin or a
  card flip rasterizes no glyph after its first frame off the identity and evicts none
  ([ADR-0430](/docs/adr/ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)).
- **`flui-engine`**: a rotated or skewed glyph outside the clip's scissor costs no GPU instance.
- **`flui-painting`**: painting a short one-line label allocates its text and its
  `Arc<ShapedParagraph>` and nothing else; a label change allocates 31 times a frame, down from 36.
