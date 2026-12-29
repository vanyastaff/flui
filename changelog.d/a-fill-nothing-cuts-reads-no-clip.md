### Changed

- **`flui-engine`**: an image, a gradient, a fill by an image or a program and a gradient over a grid of points that only
  a rectangle clips are drawn by a shader with no test for a rounded clip: a photograph over a full window takes 1.18 ms
  of a UHD 770 in place of 1.42, and a radial gradient 1.09 in place of 1.20
  ([ADR-0510](/docs/adr/ADR-0510-the-runs-of-a-segment-have-one-order-and-every-pass-draws-in-it.md) §6). A registered
  program has two pipelines for a rectangle under `SrcOver`, one of them for this.
- **`flui-painting`**: a fragment program may not name a thing `may_be_clipped`: the renderer's own shaders do.
