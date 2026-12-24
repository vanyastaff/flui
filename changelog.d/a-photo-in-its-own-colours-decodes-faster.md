### Changed

- **`flui-painting`**: a photo that carries a colour profile decodes about seven times faster. A
  12-megapixel Display P3 JPEG went from 900 to 132 ms, and from 1395 to 222 ms where its colours
  leave sRGB; a 16-bit PNG from 1590 to 392 ms; a plain JPEG from 79 to 58 ms (one core of a
  2.1 GHz Xeon). The bytes of an image within sRGB may differ from before by one code.
