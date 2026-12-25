### Changed

- **`flui-engine`**: a fill by an image shader or a fragment program is drawn in the pass of the draws
  around it, reads a rounded clip in place and keeps its bindings between frames, where each took a render
  pass, a clip mask and a bind group of its own: 24 tiled cards are one pass in place of 25
  ([ADR-0524](/docs/adr/ADR-0524-a-fill-by-an-image-or-a-program-is-a-draw-of-the-pass-its-neighbours-share.md)).
- **`flui-engine`**: a box shadow and a blurred rounded box under a rounded clip read the clip in place too,
  where each clip took a mask.
- **`flui-engine`**: the box of a fragment program is fitted to the device grid as any other box is, so it
  leaves no seam beside its neighbours; its `uv` spans the box as it was drawn.

### Fixed

- **`flui-engine`**: a rounded box filled by an image shader or a fragment program under `BlendMode::Src`,
  `Clear`, `DstIn` and the other modes that write where the source is empty no longer erases what stands in
  its corners.
