### Changed

- **`flui-engine`**: an image drawn through a colour filter shares the render pass of what is
  around it, where each took a pass of its own. A filter that comes to a product with one colour
  (`SrcIn`, `Modulate`, `DstIn`, `DstOut`, and `SrcAtop` of an opaque colour) is part of the
  draw's own data, so a row of icons tinted in as many colours is one draw call. An image, a
  gradient or a path under a blend mode and a filtered image no longer keep a page from skipping
  the pixels its opaque boxes hide.
