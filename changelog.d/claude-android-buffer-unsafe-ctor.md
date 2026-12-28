### Changed

- `AndroidHardwareBuffer::from_raw_addr` in `flui-layer` is now `unsafe`.
  The engine hands the address to the NDK and to Vulkan as it is, so safe
  code could pass any address and have the raster thread dereference it. A
  caller now promises a live `AHardwareBuffer` with a held reference.
