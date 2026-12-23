### Changed

- **`flui-engine`**: images, gradients, text, paths and shapes under one rounded clip (`ClipRRect`,
  `ClipOval`, a superellipse) are cut in their own shader, inside a list's viewport too, with no
  mask, no pass and no texture. A rounded card in a viewport is drawn front to back again. An
  antialiased clip edge follows the area the shape has of a pixel, exactly along a straight side,
  in place of the 64 samples a mask counted, and a `ClipRRect` far from the origin of its canvas, or
  growing from nothing there, is cut where it stands. A card turned edge on or skewed by more than
  its height, a shadow, and a draw whose blend mode needs its coverage apart still take a mask
  (ADR-0489).
- **`flui-engine`**: a hard clip a rounding step wider than whole pixels keeps no extra row or
  column.
