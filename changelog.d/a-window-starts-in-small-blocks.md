### Changed

- **`flui-engine`**: on Direct3D 12 and Vulkan a device takes its memory from the driver in blocks that begin at 32 MiB and
  double, where the first was of 128 MiB, and on Direct3D 12 it makes room for 262 144 descriptors, not a million. A
  small program holds 209 MiB where it held 461 on an Intel UHD 770, and 266 where it held 494 on an NVIDIA RTX 3070 Ti
  ([ADR-0461](/docs/adr/ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md) §6).
- **`flui-engine`**: a pipeline layout is made with the first pipeline over it, by the thread that builds that pipeline
  ([ADR-0513](/docs/adr/ADR-0513-a-pipeline-is-built-once-a-device-by-whoever-needs-it-first-and-found-in-one-table.md) §1).
  The first frame of a program Intel's Direct3D 12 driver has never seen waits 1.2 s where it waited 2.5.

### Fixed

- **`flui-engine`**: a frame with more shader fills, layers, shadows of paths or 3D cards than Direct3D 12 has room to bind
  is refused, where the device was lost.
