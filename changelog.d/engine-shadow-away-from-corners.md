### Changed

- **`flui-engine`**: the shadow of a rounded box costs its eight-row blur only near its corners. Four sigma from every corner along one axis it is the product of its edges, so a list of full-width shadowed cards scrolled at 3840 by 2160 takes 14 ms of GPU time a frame on an Intel UHD 770 instead of 37 ([ADR-0479](/docs/adr/ADR-0479-a-shapes-blur-is-its-convolution-with-the-gaussian-integrated-row-by-row.md)).
