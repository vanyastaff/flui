### Changed

- **`flui-engine`**: `ImageFilter::Dilate` and `Erode` take one to three passes of a few samples along each
  axis where they took one pass over the whole window. A radius of 512 device pixels reads 62 samples a
  pixel and read 2050, one of 10 reads 20 and read 42, and the pixels are the same. A frame can hold as many
  times more of them before its sampling budget refuses it.

### Fixed

- **`flui-engine`**: a program filter (`ImageFilter::Program`) no longer draws past a clip inside the
  filtered subtree, where a partial frame left what an earlier one had written.
