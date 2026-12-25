### Changed

- **`flui-painting`**: the first frame of text that turns, zooms or is larger than 64 pixels makes
  its glyphs 5.5 times faster, with the same texels. The distance fields of 53 Latin letters went
  from 24.4 to 4.4 ms, of 200 Chinese characters from 300 to 51 ms (one core of a 2.1 GHz Xeon).
