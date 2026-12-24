### Changed

- **`flui-engine`**: a page of the glyph atlas is made of tiles that fill once and are given up whole, which holds more glyphs in the same memory and drops the copy of its texels the engine kept in main memory. A page that grows is copied on the GPU, so the frame it grows in sends no glyph again, and a page nobody reads gets smaller by itself. Glyphs of an application and of its plugins stay side by side, so a frame that draws the other's scene rasterizes nothing again ([ADR-0511](/docs/adr/ADR-0511-a-glyph-page-is-made-of-tiles-that-fill-once-and-empty-whole.md)).

### Fixed

- **`flui-engine`**: a glyph left out of a frame because its page was full is drawn in the window's next frame when that frame's end made room for it, instead of staying out until something else repaints it.
