### Fixed

- An image drawn with `FilterQuality::None`, by itself or as the fill of a shape or an image of a fragment program,
  shows the same texels on every graphics card where the middle of a pixel lies between two of them, as it does in a
  picture moved by half a pixel or drawn at half its size. The later texel is shown; before, a card chose for each
  pixel, and a column could be shown twice or left out.
