### Fixed

- Clamped ellipsized cluster ranges to `kept_text` in `flui-painting` so ellipsis ligatures or combining marks never expose byte indices past the kept prefix or mid-UTF-8 character.
- Bounded `ColrCanvas::rasterize_transformed_outline` mask extents and moved finite/extent checks ahead of the MSDF branch in `FontRasterizer::rasterize` (with checked `i32` bounds in `generate_msdf`).
- Kept `TextContext::ellipsize` hard-break stripping from crossing `line_start` on empty trailing lines.
- Aligned `ShapeKey::matches` with `hash_text_style` so paint-only style changes share cached layouts, and enforced `MAX_ENTRY_BYTES` before cloning `ParagraphSpec` spans.

### Changed

- Replaced quadratic scans in `ParagraphLayout::line_run`, `ParagraphLayout::caret_at`, and `TextContext::ellipsize` with linear / binary-search passes, and made `TextSpan::to_plain_text` iterative.
