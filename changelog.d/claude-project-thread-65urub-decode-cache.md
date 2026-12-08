### Added

- **`flui-assets`**: `ImageRequest` says what size of a source a load keeps: `full()` keeps the
  source, and `new(size_for)` keeps the size a `Send + Sync` function answers for the source's
  size; `decode_size` returns it, each axis in `1..=source` (ADR-0422).

### Changed

- **`flui-assets`**: `ImageCache::load(source, request, services)` and
  `ImageCache::get(source, request)` take an `ImageRequest` and answer a `DecodedImage` (the
  pixels and the source's size) instead of an `Image`. The cache keeps one entry per source: its
  largest decode and, while that decode is below the source, the encoded bytes, which count
  against the budget and go first under memory pressure. Requests joined to one load decode once
  at their per-axis largest size; a request the entry covers answers at once; a larger one
  decodes again from the kept bytes, or reads the source again once pressure dropped them, with
  at most one such load in flight per source. `flui-widgets` requests the full source.
