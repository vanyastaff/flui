### Fixed

- **`flui-engine`**: windows that share the glyph atlas no longer evict each other's glyphs. Each shown window keeps the glyphs its latest submitted frame drew while another window draws, so two windows whose glyphs overflow a page together grow it once instead of rasterizing every glyph on every frame; a hidden or closed window keeps none.
