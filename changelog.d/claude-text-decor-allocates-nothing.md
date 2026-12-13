### Changed

- **`flui-painting`**: a `TextPainter` that keeps its layout through a colour change compares the old and new span colours without copying the spans' text, and a paragraph that paints nothing besides its glyphs builds no decor. Recolouring a one-span plain paragraph asks the heap once (for the colours its layout records) where it asked eleven times, and each layout of a paragraph that paints only its glyphs makes two fewer allocations (`dashboard_startup_3000`: 677 232 to 647 140 allocations).
