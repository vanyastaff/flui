### Fixed

- **`flui-engine`**: windows that share the glyph atlas no longer evict each other's glyphs or each other's kept recordings. A full glyph page now grows before it evicts and evicts only at the device's page limit, the least recently used glyphs an earlier frame drew, so two windows whose glyphs overflow a page together grow it once instead of rasterizing each other's glyphs and recording every chunk again on every frame (ADR-0480).
