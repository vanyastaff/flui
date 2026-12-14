### Changed

- `DisplayList` in `flui-painting` holds its first command inline and moves to a buffer of at least four commands once it holds more, so a paint run of one command records without a heap allocation and no list asks the heap more often than before: `dashboard_resize_3000` makes 311 955 fewer allocations and `first_frame_1000_rows` 1 000 fewer. A list is 56 bytes larger, and so is everything that holds one inline, such as a recorder's fragment op and a scene chunk.
