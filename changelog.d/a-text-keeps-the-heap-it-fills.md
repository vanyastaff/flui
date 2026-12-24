### Changed

- **`flui-painting`**: a laid-out text keeps the heap it fills. "Margaret Hamilton" takes 2.4 kB with its
  `TextPainter` in place of 4.3, a page of 3 000 orders 18.5 MB less, a `LongTextPainter` of 10 000 lines 8.9 MB in
  place of 13.8. A `TextPainter` is 376 bytes in place of 1 008.
