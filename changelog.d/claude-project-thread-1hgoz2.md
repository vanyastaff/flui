### Fixed

- **`flui-driver`**: a touch the Windows lane lifts is gone at once. It was left hovering over the window,
  and the app received one more touch move after the release.
- **`flui-driver`**: a web build in headless Chrome on a Linux host with no GPU keeps its WebGPU device. It
  lost the device at every frame, and on a busy host stopped drawing.
