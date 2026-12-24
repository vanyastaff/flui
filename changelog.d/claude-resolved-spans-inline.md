### Changed

- **`flui-painting`**: a `TextPainter` layout resolves its spans into room the `TextContext` keeps from one layout to the next instead of into a heap list of its own, so each layout of a one-span paragraph makes one allocation fewer and no longer asks for room for four spans (`dashboard_resize_3000`: 1 325 980 to 1 192 444 allocations, 484 900 835 to 352 433 123 bytes).
