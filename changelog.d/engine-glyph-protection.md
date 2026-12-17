### Fixed

- **`flui-engine`**: windows that share the glyph atlas no longer evict each other's glyphs. A full page evicts only the glyphs no frame of any window used in the last 128 frames before it grows, so two windows whose glyphs overflow a page together grow it once instead of evicting and rasterizing each other's glyphs again on every frame; at the device's page limit it evicts the least recently used glyph an earlier frame drew.
