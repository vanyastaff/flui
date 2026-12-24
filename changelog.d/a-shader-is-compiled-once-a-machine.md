### Changed

- **`flui-engine`**: on Windows the pipeline warm-up compiles no shader an earlier launch of the application compiled.
  The engine keeps the Direct3D 12 bytecode of its shaders and of the application's registered fragment programs in the
  application's machine-local storage (`gpu-pipeline-cache`), where it kept the driver's cache on Vulkan. The first frame
  of a second launch with a gradient and a rounded clip takes 16 to 18 ms where it took 196 ms, on an Intel UHD 770 and an
  NVIDIA RTX 3070 Ti ([ADR-0519](/docs/adr/ADR-0519-on-direct3d-12-the-engine-compiles-its-shaders-itself-and-keeps-their-bytecode-between-runs.md)).
