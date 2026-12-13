### Changed

- **`flui-painting`**: a `TextPainter` that keeps its layout through a colour change compares the old and new span colours without copying the spans' text, and a paragraph that paints nothing besides its glyphs builds no decor, so recolouring a plain paragraph asks the heap once (for the colours its layout records) where it asked eleven times, and each layout of such a paragraph asks twice less (`dashboard_startup_3000`: 677 232 to 647 140 allocations).
