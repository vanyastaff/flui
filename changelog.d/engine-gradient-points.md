### Changed

- **`flui-engine`**: a gradient costs the GPU a third to a half of what it did: its colours are converted
  once, ahead of the frame, into as many even points as they need to stay within a quarter of an 8-bit
  step, and a pixel mixes two of them. Gradients with a hard edge and on small shapes are read by their
  stops as before. The dither of every gradient has another pattern
  ([ADR-0525](/docs/adr/ADR-0525-a-gradients-colours-are-even-points-a-pixel-mixes-two-of.md)).
