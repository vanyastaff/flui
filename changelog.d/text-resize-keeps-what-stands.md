### Changed

- A `TextPainter` of left-aligned, left-to-right text with no ellipsis cut keeps its lines, and prepares no span, at a width known to break the same ones: any wider box once all its lines fit, and for wrapped text the widths the last breaking found on the side the width was moving to. A breaking at a new width reuses the shaping, as before.
- A `TextPainter` collects the glyphs of its paragraph when it is first painted instead of at each layout, so text laid out and never drawn collects none.

### Fixed

- Painting text with a shadow no longer hangs where a face names a glyph id past 65,535 and the `tracing` subscriber that hears the warning paints the same `TextPainter`.
