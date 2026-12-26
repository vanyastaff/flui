### Added

- **`flui-painting`**: `BlurKernel`, how the renderer draws a blur whose long axis lies off the device's:
  its two axes, the oblique `BlurLine` with the `LineStep`s that draw it, and how far they read.
  `DeviceKernel::correlation` says how the two axes of a blur go together.

### Fixed

- **`flui-engine`**: a blur of two sigmas under a turn, and any blur under a shear or a turned uneven
  scale, is drawn as it is stated, as Flutter and CSS draw it. It was drawn along the device axes, wider
  across its long axis and narrower along it: a streak turned by an eighth became an even blur.
