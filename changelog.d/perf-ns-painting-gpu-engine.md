### Changed

- Reduced per-draw, per-glyph, and texture-cache hot-path overhead in `flui-painting` and `flui-engine`:
  - Exposed `RunKey::has_vector_color` and `RunKey::has_color`, hoisted them out of per-glyph loops in `ParagraphRecorder` to skip `FontRegistry` lookups for non-color fonts, and eliminated the redundant `contains_key` lookup in `FontRegistry::prepare_run`.
  - Avoided computing `quick_hash` and hashing twice when `PaintPool` uses its indexed path.
  - Added `DisplayList::is_identity_transform` pointer-identity fast path and checked `active_transform` pointer identity before full 16-`f64` matrix comparisons in `LayerDispatcher::with_transform`.
  - Deferred `image.clone_handle()` in `TextureCache::load_inner` to cache misses so warm texture hits avoid an atomic `Arc` clone and drop.
