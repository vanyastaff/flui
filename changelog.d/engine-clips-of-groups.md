### Changed

- **`flui-engine`**: a frosted panel, a translucent or filtered layer and a rectangle clip in an
  animated scale are clipped where they are drawn, with no mask texture and no render pass of its
  own. On the CPU a frame of 24 frosted rounded cards in a zoom takes a sixth of what it took, and a
  list in a zoomed viewport an eighth
  ([ADR-0489](/docs/adr/ADR-0489-a-draw-under-one-rounded-clip-is-cut-by-the-slot-it-carries-in-every-pass.md)).

### Fixed

- **`flui-engine`**: a backdrop filter ends on the same pixel as the fill that tints its panel at a
  fractional device pixel ratio; it could start one pixel before it.
- **`flui-engine`**: a `Clear`, `Src` or `DstIn` under an antialiased rectangle clip that stands on
  whole pixels draws on every device and target, as under a hard one. It was refused where the
  device blends from one source and the target cannot be read.
- **`flui-engine`**: two hard clips that share a side never draw a pixel of that side twice and never
  leave one out, at any angle and far across a wide window.
