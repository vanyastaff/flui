### Changed

- **`flui-engine`**: a page in a gradient costs the GPU half to two thirds of what it did: the gradient's
  colours are converted once, ahead of the frame, into as many even points as they need to look the same
  in eight bits, and a pixel mixes two of them. Gradients with a hard edge and on small shapes are read by
  their stops as before. The dither of every gradient has another pattern
  ([ADR-0525](/docs/adr/ADR-0525-a-gradients-colours-are-even-points-a-pixel-mixes-two-of.md)).
