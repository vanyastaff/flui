### Added

- **`flui-cli`**: `flui check` goes each way that led back to the same screen again and again, and
  names the ones that leave memory behind every time, with the bytes. The score has a memory part,
  and `--against` fails for a way that left nothing behind before.
- **`flui-driver`**: `Explore::repeating_for` and `Exploration::repeated` do the same for a program,
  and `Driver::app_memory` reads what an application holds on its heap.
- **`flui-protocol`**: `app.memory`, in version 0.95.
- **`flui`**: the feature `heap-count` counts what the application holds on its heap, by a global
  allocator, `flui_foundation::heap::CountingSystemAllocator`. An application with its own does not build with it.
