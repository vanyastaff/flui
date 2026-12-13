### Changed

- **`flui-painting`**: a `TextPainter` layout keeps a one-span paragraph's resolved span inline instead of in a heap list, so each such layout makes one allocation fewer and no longer asks for room for four spans (`dashboard_resize_3000`: 1 325 980 to 1 192 444 allocations, 484 900 835 to 352 433 123 bytes).
