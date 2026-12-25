### Added

- **`flui-engine`**: a backdrop filter runs any image filter a layer filter runs, a `Compose`
  chain, a colour matrix, a LUT and a morphology included, over one copy of the backdrop
  (ADR-0468). A backdrop chain past 16 steps or 8 nested compositions, and one whose reads leave
  the frame range, are new refusals; a backdrop filter whose target format is not RGBA8, BGRA8 or
  Rgba16Float is `Error::UnsupportedBackdropFilter`.

### Changed

- **`flui-engine`**: a blur or morphology after a `Transform` step in a `Compose` chain takes the
  lengths that step maps it to, on a layer filter and a backdrop alike: a blur of 4 after a 2x
  magnifier blurs by 8 device pixels, and a dilation of 4 dilates by 8. The damage closure of
  `flui-layer` grows such a layer by the magnified kernel.
- **`flui-engine`**: a layer filter's `Compose` chain gains a refusal it did not have, a
  recording error: more than 16 steps or 8 nested compositions.
- **`flui-engine`**: a layer filter and a backdrop charge a frame by one model, the passes' work
  and objects; their textures are the layer pool's loans, which the memory ledger counts.
