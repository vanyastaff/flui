### Changed

- **`flui-painting`**: an outer `BoxShadow` is drawn as authored: at its own offset, at its colour's
  full alpha and blurred by the sigma Flutter and Skia use (`0.57735 · blur_radius + 0.5`), wider
  than CSS, whose sigma is half the blur radius. It was drawn as a Material elevation of
  `blur_radius`, further down, fainter and wider. An application that raised a colour's alpha or
  changed an offset to make up for that lowers it again.
- **`flui-painting`**: an outer shadow's corners follow the current draft of CSS Backgrounds 3 for
  its spread: a square box casts a square shadow, a round one a round shadow, and a radius below the
  spread grows by less than the spread, the less of its box it covers.
- **`flui-widgets`**: `RawMagnifier` cuts its outline out of its outer shadows, so they fall around
  the glass and never darken what it shows. An inset shadow falls on the glass, inside the border.

### Removed

- **`flui-painting`**: `Shadow::convert_radius_to_sigma`, `Shadow::blur_sigma` and the same two on
  `BoxShadow`: `BlurSigma::from_blur_radius` converts a blur radius.

### Fixed

- **`flui-painting`**: an outer `BoxShadow` with a `blur_radius` of 0 draws its whole silhouette with
  a hard edge, at its offset and grown by its spread; it drew nothing. With only a spread it shows
  as a ring around an opaque box, and through a transparent one. Under a `BoxShape::Circle` it
  shares the circle's centre at any fractional position, and so does the cut of the circle's image.
- **`flui-painting`**: a `BoxShape::Circle` whose border sides share one colour and differ in width
  draws the border; it drew nothing.
- **`flui-painting`**: a border keeps its width along rounded corners whose radii overlap on a side
  of the box, and an inset `BoxShadow` follows the border's inner edge there. The radii are fitted
  once, and the inner edge is derived from the fitted ones.
- **`flui-painting`**: a `tracing` subscriber that panics on a decoration's one-time warning no
  longer makes every later paint of such a decoration panic.
- **`flui-rendering`**: the contrast audit reads a shadow's reach in device space, so a shadow
  under a transform that scales one axis more than the other darkens all the text it falls under.
- **`flui-widgets`**: a `RawMagnifier` whose parent lays it out at another size than it asks for
  enlarges about the centre of the size it got, and clips to it; its circle stayed where the
  requested size put it. It is built for the size it is laid out at, so it no longer answers a dry
  layout, nor an intrinsic size along a side asked for as infinite.
