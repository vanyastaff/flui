### Added

- **`flui-engine`**: a backdrop filter runs any image filter a layer filter runs, a `Compose`
  chain, a colour matrix, a LUT and a morphology included, over one copy of the backdrop
  (ADR-0468). A backdrop chain past 16 steps or 8 nested compositions, and one whose reads leave
  the frame range, are new refusals; a backdrop filter whose stated length is not finite,
  negative or no `f32`, whose kernel a rotation or shear moves off the device axes, or whose
  target format is not RGBA8, BGRA8 or Rgba16Float, is `Error::UnsupportedBackdropFilter`.

### Changed

- **`flui-engine`**: a blur or morphology after a `Transform` step in a `Compose` chain takes the
  lengths that step maps it to, on a layer filter and a backdrop alike: a blur of 4 after a 2x
  magnifier blurs by 8 device pixels, and a dilation of 4 dilates by 8. The damage closure of
  `flui-layer` grows such a layer by the magnified kernel.
- **`flui-engine`**: a layer filter's `Compose` chain gains refusals it did not have, each a
  recording error that fails the frame: more than 16 steps or 8 nested compositions, a blur of
  unequal sigmas or an equal-sigma blur under a shear after a turning or shearing `Transform`
  step, and a dilation or erosion after a `Transform` step that turns by other than a quarter
  turn or shears. A length a `Compose` step states is held to the lone filter's rule (finite,
  not negative, an `f32` that keeps a nonzero value nonzero), with no upper bound: the device
  pass caps what it draws.
- **`flui-engine`**: a layer filter and a backdrop charge a frame by one model, the passes' work
  and objects; their textures are the layer pool's loans, which the memory ledger counts.
