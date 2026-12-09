### Added

- **`flui-assets`**: `ImageRequest` says what size of a source a load keeps: `full()` keeps the
  source, and `new(size_for)` keeps the size a `Send + Sync` function answers for the source's
  size; `decode_size` returns it, each axis in `1..=source` (ADR-0422).

### Changed

- **`flui-assets`**: `ImageCache::load(source, request, services)` and
  `ImageCache::get(source, request)` take an `ImageRequest` and answer a `DecodedImage` (the
  pixels and the source's size) instead of an `Image`. The cache keeps one entry per source: its
  largest decode and, while that decode is below the source, the encoded bytes, which count
  against the budget and go first: an entry is kept with them only when they fit beside every
  entry already kept, so they never evict another entry, memory pressure takes them from every
  entry before it evicts one, and a load in flight during pressure settles without them.
  Requests joined to one load decode once at the per-axis largest size of those still waiting; a
  request that joins after that size was chosen is admitted again once the load succeeds or
  fails on the panics of every request that sized it, and answers any other failure. A request
  the entry covers answers at once; a larger one decodes again from the kept bytes, or reads the
  source again once they were dropped, with at most one such load in flight per source. A failed
  upgrade answers its error and leaves the entry in place. An `ImageRequest` whose size function
  panics fails its own load alone with `Panicked`, in `load`, and `get` answers `None` for it.
  `get` and `load` make an entry most recently used only when it covers the request.
  `flui-widgets` requests the full source.
