### Changed

- **`flui-engine`**: a draw that its rounded clip holds whole is drawn as one under no clip, and a pixel in the
  middle of a clip no longer asks for its shape
  ([ADR-0489](/docs/adr/ADR-0489-a-draw-under-one-rounded-clip-is-cut-by-the-slot-it-carries-in-every-pass.md)).
  On an Intel UHD 770 the GPU draws a page of cards in one rounded clip in 0.59 ms in place of 3.51 ms, 0.48 ms
  without the clip.
- **`flui-engine`**: an opacity layer of draws that do not overlap needs no target of its own inside a rounded
  clip that holds them.
- **`flui-engine`**: 159 rounded clips fit one render pass, where 63 did.
