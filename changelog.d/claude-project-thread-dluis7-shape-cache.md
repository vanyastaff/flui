### Changed

- **`flui-painting`**: the shape cache of a text context keeps the labels of a page of a few
  thousand rows (16 384 paragraphs, 32 MiB by its estimate) instead of one screen (128 paragraphs,
  512 KiB), found by hash in constant time, so a page shown again, a filter cleared or a window
  resized back shares the shapings of its last layout. On the 3 000-row dashboard a page switch
  shapes 2 357 paragraphs instead of 4 385.
