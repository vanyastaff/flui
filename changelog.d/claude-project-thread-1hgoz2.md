### Fixed

- **`flui-driver`**: a touch the Windows lane lifts is gone at once. It was left hovering over the window,
  and the app received one more touch move after the release.
- **`flui-driver`**: a web build in headless Chrome on a Linux host with no GPU but a software Vulkan driver keeps
  its WebGPU device. It
  lost the device at every frame, and on a busy host stopped drawing.
- **`flui-native`**: on the web, the address the page opened with reaches the application with its
  fragment again, unless the page routes by hash.
- **`flui-driver`**: a trace keeps the recording of an app that animates through a long command. It
  lost the oldest events past 1024, about seventeen seconds of frames.
