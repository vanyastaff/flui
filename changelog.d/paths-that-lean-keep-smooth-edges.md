### Fixed

- **`flui-engine`**: a path filled with an image or a fragment program had stepped edges under a transform that leaned
  it by more than 30 degrees, a shear or a turn under an uneven scale, and where it was more than some 4,000 pixels a side.
  Its edges are smooth there too. A path in a colour has edges of 256 levels in place of five in those cases, and under
  the blend modes that read what is under them, `Overlay` to `Luminosity`.
