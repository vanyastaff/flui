### Security

- Used checked `u64` multiplication in `decode_ktx2` (`Image::decode` / `Image::decode_at`) so overflowing KTX2 dimensions saturate to `u64::MAX` (`ImageDecodeError::TooLarge`) instead of panicking in debug or wrapping in release.

### Added

- Added `Image::try_solid_color` returning `Result<Image, ImageDataError>` and routed `Image::solid_color` through `rgba8_byte_len` with a documented `# Panics` contract so overflowing dimensions fail cleanly instead of wrapping.

### Fixed

- Included `text_align`, `direction`, `default_style`, and per-span `TextStyle` layout fields plus glyph `color` in `ShapeCache`'s `spec_hash` (with `-0.0` normalized to `+0.0`), and rejected entries exceeding `bounds.bytes` or zero `entries`/`seen` bounds in `ShapeCache::offer` before evicting live paragraphs.
- Memoized derived background rects, shadow silhouettes (`Arc<ShapedParagraph>`), and decoration stretches in `SpanDecor` so repeated `TextPainter::paint` calls reuse them without rebuilding `SpanSourceMap` or re-parsing font tables.
- Added precomputed segment AABBs and squared-distance pruning before `sqrt` in `generate_msdf`.
- Contained waiter hand-off panics in `OrderedSlots::release` and `DecodedImages::start` (retiring `unrun` and `slot` through `FirstPanic`) to prevent double-panic aborts and preserve the first panic, pruned dead `Weak` entries in `SharedPriority::vote` only at capacity, added a single-lock `ImageRequest::is_full()` fast path in `DecodedImages::cached`, and skipped redundant `reprioritize` calls when creating fresh unqueued image loads.
