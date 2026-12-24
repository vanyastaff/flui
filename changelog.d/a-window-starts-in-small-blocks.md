### Changed

- **`flui-engine`**: a device takes its memory from the driver in blocks that begin at 8 MiB and double, where it began at
  128 MiB for every kind of memory, and on Direct3D 12 it makes room for 262 144 descriptors, not a million. A program
  with a drawn window holds @@AFTER_MIB@@ MiB where it held @@BEFORE_MIB@@
  ([ADR-0461](/docs/adr/ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md) §6).
- **`flui-engine`**: a pipeline layout is made with the first pipeline over it, by the thread that builds that pipeline
  ([ADR-0513](/docs/adr/ADR-0513-a-pipeline-is-built-once-a-device-by-whoever-needs-it-first-and-found-in-one-table.md) §1).
  The first frame of a program Intel's Direct3D 12 driver has never seen waits @@NEVER_UHD@@ where it waited 1.9 s.
