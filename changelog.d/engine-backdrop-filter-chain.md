### Added

- **`flui-engine`**: a backdrop filter runs any image filter a layer filter runs, a `Compose`
  chain, a colour matrix, a LUT and a morphology included, over one copy of the backdrop
  (ADR-0468). A host floor (the target format, a length that is not finite, a kernel a rotation
  or shear moves off the device axes, a chain past 16 steps or 8 nested compositions) is still
  `Error::UnsupportedBackdropFilter`.

### Changed

- **`flui-engine`**: a blur or morphology after a `Transform` step in a `Compose` chain takes the
  lengths that step maps it to, on a layer filter and a backdrop alike: a blur of 4 after a 2x
  magnifier blurs by 8 device pixels. A layer chain whose turning transform precedes a blur of
  unequal sigmas is refused with a recording error instead of being drawn along unturned axes.
